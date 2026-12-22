//! Runs one program inside an AppContainer, the way `sandbox-exec` does on a Mac.
//!
//! still starts itself as `still --jail ...`. That copy makes the container, starts the program in
//! it with its own input and output, and waits for it. If that copy ends, for any reason, Windows
//! ends the program too.
//!
//! A program in a container can read what Windows itself is made of, and nothing of the person's.
//! It is given its own file, and one folder at most. It may connect out only if it was made with
//! that permission, and it can't be reached from another program or computer.

use super::{wide, windows_folder};
use crate::os::{quiet, Cage};
use anyhow::{bail, Context, Result};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, SetHandleInformation, ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_W,
};
use windows::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName};
use windows::Win32::Security::{
    ACE_FLAGS, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
};
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess, InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_UNICODE_ENVIRONMENT, DETACHED_PROCESS, EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

/// Read, write, and delete, but not hand its rights to someone else.
const CHANGE: u32 = 0x0013_01BF;
const READ_AND_RUN: u32 = 0x0012_00A9;
/// Windows' "internet, outgoing" permission. It covers every port, which a Mac's sandbox can narrow to 443.
const INTERNET: &str = "S-1-15-3-1";
static NO_CHILDREN: u32 = 1;
/// Windows' whole window system refuses the program: no screen, no clipboard, no keys. A program that asks for it can't start.
static NO_WINDOWS: u64 = 1 << 28;

/// The words that follow `still --jail`.
pub fn caged(cage: &Cage, args: &[OsString]) -> Result<Command> {
    let or_none = |path: Option<&Path>| path.map_or_else(|| OsString::from("-"), |path| path.as_os_str().to_owned());
    let mut command = quiet(launcher()?);
    command.arg("--jail").arg(cage.name).arg(if cage.online { "online" } else { "offline" }).arg(if cage.blind { "blind" } else { "seeing" });
    command.arg(or_none(cage.folder)).arg(or_none(cage.partner)).arg(cage.program).args(args);
    command.env_clear().envs(kept()).current_dir(windows_folder());
    Ok(command)
}

/// This program. A test is a program of its own, somewhere below the folder with the real one.
fn launcher() -> Result<PathBuf> {
    let me = std::env::current_exe()?;
    if me.file_stem().is_some_and(|name| name == "still" || name == "still-app") {
        return Ok(me);
    }
    Ok(me.ancestors().skip(1).map(|folder| folder.join("still.exe")).find(|path| path.is_file()).unwrap_or(me))
}

/// The little that Windows' own libraries need to start. The person's other variables stay out.
fn kept() -> impl Iterator<Item = (OsString, OsString)> {
    ["SystemRoot", "SystemDrive", "windir", "LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"]
        .into_iter()
        .filter_map(|name| Some((name.into(), std::env::var_os(name)?)))
}

/// What `still --jail` does. Returns the program's own exit code.
pub fn serve(words: &[OsString]) -> Result<u32> {
    let [name, online, blind, folder, partner, program, args @ ..] = words else { bail!("--jail is for still itself") };
    let path = |word: &OsString| (word != "-").then(|| PathBuf::from(word));
    let (folder, partner, program) = (path(folder), path(partner), PathBuf::from(program));
    let cage = Cage {
        name: name.to_str().context("name")?,
        program: &program,
        partner: partner.as_deref(),
        folder: folder.as_deref(),
        online: online == "online",
        blind: blind == "blind",
    };
    // SAFETY: these are this process's own.
    let mine = unsafe { [GetStdHandle(STD_INPUT_HANDLE)?, GetStdHandle(STD_OUTPUT_HANDLE)?, GetStdHandle(STD_ERROR_HANDLE)?] };
    let inside = Inside::start(&cage, args, mine)?;
    // The program has its own copies. With these open, still would not see it close its output.
    for handle in mine.iter().enumerate().filter(|(at, handle)| !mine[..*at].contains(handle)).map(|(_, handle)| *handle) {
        // SAFETY: nothing here reads or prints after this.
        let _ = unsafe { CloseHandle(handle) };
    }
    inside.wait()
}

/// A program running in a container. It ends when this is dropped.
pub struct Inside {
    process: Handle,
    _job: Handle,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: it is open, and only closed here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Inside {
    pub fn start(cage: &Cage, args: &[OsString], stdio: [HANDLE; 3]) -> Result<Self> {
        let container = container(cage.name)?;
        for program in [Some(cage.program), cage.partner].into_iter().flatten() {
            // What came with Windows, or is in Program Files, can be read already, and says no here.
            let _ = allow(program, container.0, READ_AND_RUN, ACE_FLAGS(0));
        }
        // SimpleX's program brings a library with it.
        let beside = cage.partner.and_then(Path::parent).and_then(|folder| std::fs::read_dir(folder).ok()).into_iter().flatten().flatten().map(|entry| entry.path());
        for library in beside.filter(|path| path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("dll"))) {
            let _ = allow(&library, container.0, READ_AND_RUN, ACE_FLAGS(0));
        }
        if let Some(folder) = cage.folder {
            allow(folder, container.0, CHANGE, OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE)?;
        }
        let internet = sid(INTERNET)?;
        // 4 means the permission is on.
        let mut permissions = [SID_AND_ATTRIBUTES { Sid: internet.0, Attributes: 4 }];
        let rights = SECURITY_CAPABILITIES {
            AppContainerSid: container.0,
            Capabilities: permissions.as_mut_ptr(),
            CapabilityCount: u32::from(cage.online),
            Reserved: 0,
        };
        let job = job(Some(if cage.partner.is_some() { 2 } else { 1 }))?;
        let mut handles: Vec<HANDLE> = Vec::new();
        for handle in stdio {
            if !handles.contains(&handle) {
                handles.push(handle);
            }
        }
        for handle in &handles {
            // SAFETY: the handle is open for as long as this call.
            unsafe { SetHandleInformation(*handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
        }
        let mut list = Attributes::new(5)?;
        list.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &raw const rights, size_of::<SECURITY_CAPABILITIES>())?;
        // Nothing else that still has open goes in with it.
        list.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_ptr(), size_of_val(&handles[..]))?;
        // It is in the job from its first instruction.
        list.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &raw const job.0, size_of::<HANDLE>())?;
        if cage.partner.is_none() {
            list.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &raw const NO_CHILDREN, size_of::<u32>())?;
        }
        if cage.blind {
            list.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, &raw const NO_WINDOWS, size_of::<u64>())?;
        }
        let mut start = STARTUPINFOEXW { lpAttributeList: list.list(), ..Default::default() };
        start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        [start.StartupInfo.hStdInput, start.StartupInfo.hStdOutput, start.StartupInfo.hStdError] = stdio;
        let mut line = command_line(cage.program, args);
        let environment = environment();
        let program = HSTRING::from(cage.program);
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: everything `start` points at is still alive here, and the texts end in a zero.
        unsafe {
            CreateProcessW(
                &program,
                PWSTR(line.as_mut_ptr()),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
                Some(environment.as_ptr().cast()),
                &HSTRING::from(windows_folder().as_path()),
                &raw const start.StartupInfo,
                &mut made,
            )
        }
        .with_context(|| format!("start {} in its sandbox", cage.program.display()))?;
        drop(Handle(made.hThread));
        Ok(Self { process: Handle(made.hProcess), _job: job })
    }

    pub fn wait(&self) -> Result<u32> {
        let mut code = 1;
        // SAFETY: the process handle is open.
        unsafe {
            WaitForSingleObject(self.process.0, INFINITE);
            GetExitCodeProcess(self.process.0, &mut code)?;
        }
        Ok(code)
    }
}

/// A group of programs that all end when the group is closed, with a largest number of them, if there is one.
fn job(most: Option<u32>) -> Result<Handle> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if let Some(most) = most {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = most;
    }
    // SAFETY: `limits` is what this kind of information is made of.
    unsafe {
        let job = Handle(CreateJobObjectW(None, PCWSTR::null())?);
        SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)?;
        Ok(job)
    }
}

/// Takes away the containers, when still is removed.
pub fn remove_all() {
    for name in crate::whatsapp::Net::ALL.map(crate::whatsapp::Net::slug).into_iter().chain(["video", "page", "map"]) {
        // SAFETY: the name outlives the call. One that was never made is no loss.
        let _ = unsafe { DeleteAppContainerProfile(&HSTRING::from(format!("still.{name}"))) };
    }
}

/// Makes every program this one starts from now on end with it, however it ends. The sign-in
/// window's browser is several of them.
pub fn take_children_along() -> Result<()> {
    let job = job(None)?;
    // SAFETY: both handles are open. This process keeps the job's until Windows closes it at the end.
    unsafe { AssignProcessToJobObject(job.0, GetCurrentProcess())? };
    std::mem::forget(job);
    Ok(())
}

/// Memory Windows made with `LocalAlloc`.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: it came from a call that says to free it this way, and only once.
        unsafe { LocalFree(HLOCAL(self.0)) };
    }
}

/// An identity Windows made, freed when this is dropped.
struct Sid(PSID, #[allow(dead_code)] Option<Local>);

fn sid(text: &str) -> Result<Sid> {
    let mut made = PSID::default();
    // SAFETY: Windows fills `made`, and it is freed once.
    unsafe { ConvertStringSidToSidW(&HSTRING::from(text), &mut made)? };
    Ok(Sid(made, Some(Local(made.0))))
}

/// The container with this name. It is made the first time.
fn container(name: &str) -> Result<Sid> {
    let id = HSTRING::from(format!("still.{name}"));
    // SAFETY: the texts outlive the calls. Windows makes the identity, and a handful of bytes for each run is not freed.
    let made = unsafe { CreateAppContainerProfile(&id, &id, &HSTRING::from("One part of still, kept apart from everything else"), None) };
    let made = match made {
        Err(err) if err.code() == ERROR_ALREADY_EXISTS.to_hresult() => unsafe { DeriveAppContainerSidFromAppContainerName(&id) },
        made => made,
    };
    Ok(Sid(made.context("Windows would not make a sandbox")?, None))
}

/// Lets the container use one file or folder. Everyone else's rights stay as they are.
fn allow(path: &Path, who: PSID, rights: u32, inherit: ACE_FLAGS) -> Result<()> {
    let name = HSTRING::from(path);
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: inherit,
        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: PWSTR(who.0.cast()), ..Default::default() },
    };
    // SAFETY: `old` lives in `about`, `new` is freed after its last use, and `who` outlives the call.
    unsafe {
        let (mut old, mut new): (*mut ACL, *mut ACL) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut about = PSECURITY_DESCRIPTOR::default();
        GetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut old), None, &mut about)
            .ok()
            .with_context(|| format!("read who may use {}", path.display()))?;
        let _about = Local(about.0);
        SetEntriesInAclW(Some(&[entry]), Some(old), &mut new).ok()?;
        let _new = Local(new.cast());
        let bytes = |list: *const ACL| std::slice::from_raw_parts(list.cast::<u8>(), usize::from((*list).AclSize));
        // Usually it was allowed the last time. Writing it again would touch every file in the folder.
        if old.is_null() || bytes(old) != bytes(new) {
            SetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, PSID::default(), PSID::default(), Some(new), None)
                .ok()
                .with_context(|| format!("let the sandbox use {}", path.display()))?;
        }
    }
    Ok(())
}

/// What a new process is given beside its command line.
struct Attributes {
    room: Vec<usize>,
}

impl Attributes {
    fn new(most: u32) -> Result<Self> {
        let mut size = 0;
        // SAFETY: the first call only says how much room is needed, and the second gets that much.
        unsafe {
            let _ = InitializeProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST::default(), most, 0, &mut size);
            let mut made = Self { room: vec![0; size.div_ceil(size_of::<usize>())] };
            InitializeProcThreadAttributeList(made.list(), most, 0, &mut size)?;
            Ok(made)
        }
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.room.as_mut_ptr().cast())
    }

    /// `value` has to outlive the process being started. The list keeps only its address.
    fn set<T>(&mut self, what: u32, value: *const T, size: usize) -> Result<()> {
        // SAFETY: the list was made for this many, and the caller keeps `value`.
        Ok(unsafe { UpdateProcThreadAttribute(self.list(), 0, what as usize, Some(value.cast()), size, None, None)? })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was made, and is not used after this.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// This copy's own variables, which `caged` already cut down.
fn environment() -> Vec<u16> {
    let mut all: Vec<(OsString, OsString)> = kept().collect();
    // Windows wants them sorted.
    all.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    all.iter().flat_map(|(name, value)| name.encode_wide().chain(wide("=").into_iter().take(1)).chain(value.encode_wide()).chain([0]).collect::<Vec<_>>()).chain([0]).collect()
}

/// The whole command as one text, quoted the way Windows programs take it apart again.
fn command_line(program: &Path, args: &[OsString]) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for word in [program.as_os_str()].into_iter().chain(args.iter().map(OsStr::new)) {
        let plain = !line.is_empty() && !word.is_empty() && word.encode_wide().all(|unit| unit != QUOTE && unit > u16::from(b' '));
        if !line.is_empty() {
            line.push(u16::from(b' '));
        }
        if plain {
            line.extend(word.encode_wide());
            continue;
        }
        line.push(QUOTE);
        let mut slashes = 0;
        for unit in word.encode_wide() {
            match unit {
                SLASH => slashes += 1,
                // Backslashes count double in front of a quote, and the quote needs one of its own.
                QUOTE => {
                    line.extend(std::iter::repeat_n(SLASH, slashes + 1));
                    slashes = 0;
                }
                _ => slashes = 0,
            }
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(SLASH, slashes));
        line.push(QUOTE);
    }
    line.push(0);
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;

    /// Runs a program of Windows' own in a container. Returns whether it was happy, and what it said.
    fn run(cage: Cage, args: &[&str]) -> (bool, String) {
        let (mut output, theirs) = std::io::pipe().unwrap();
        let none = std::fs::File::open("NUL").unwrap();
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (input, sink) = (HANDLE(none.as_raw_handle()), HANDLE(theirs.as_raw_handle()));
        let inside = match Inside::start(&cage, &args, [input, sink, sink]) {
            Ok(inside) => inside,
            Err(err) => return (false, format!("{err:#}")),
        };
        drop(theirs);
        let mut said = Vec::new();
        output.read_to_end(&mut said).unwrap();
        (inside.wait().unwrap() == 0, String::from_utf8_lossy(&said).trim().to_string())
    }

    fn system(name: &str) -> PathBuf {
        windows_folder().join("System32").join(name)
    }

    #[test]
    fn the_sandbox_keeps_the_bridge_in_its_own_folder() {
        let dir = crate::os::plain(crate::private::scratch("sandbox").canonicalize().unwrap());
        let inside = dir.join("in");
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(dir.join("secret"), "x").unwrap();
        std::fs::write(inside.join("own"), "mine").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (cmd, curl) = (system("cmd.exe"), system("curl.exe"));
        let bridge = |program| Cage { name: "test-bridge", program, partner: None, folder: Some(&inside), online: true, blind: true };
        let shell = |words: &[&str]| run(bridge(&cmd), &[&["/d", "/c"], words].concat());
        assert_eq!(shell(&["type", inside.join("own").to_str().unwrap()]), (true, "mine".to_string()), "its own file must be readable");
        let written = shell(&["echo", "hi>", inside.join("new").to_str().unwrap()]);
        assert!(written.0 && inside.join("new").exists(), "its own folder must take a new file: {written:?}");
        let other = shell(&["type", dir.join("secret").to_str().unwrap()]);
        assert!(!other.0, "another file was readable: {other:?}");
        let child = shell(&["whoami.exe"]);
        assert!(!child.0, "another program started: {child:?}");
        let clip = system("clip.exe");
        let taken = run(bridge(&clip), &[]);
        assert!(!taken.0, "the clipboard was within reach: {taken:?}");
        let page = inside.join("page");
        let web = run(bridge(&curl), &["-sS", "-o", page.to_str().unwrap(), "-w", "%{http_code}", "https://github.com/robots.txt"]);
        assert_eq!(web, (true, "200".to_string()), "names and port 443 must work");
        let here = run(bridge(&curl), &["-sS", "--max-time", "3", &format!("http://127.0.0.1:{port}")]);
        assert!(!here.0, "a program on this PC was reachable: {here:?}");
        drop(listener);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_networks_cannot_read_each_other() {
        let dir = crate::os::plain(crate::private::scratch("neighbors").canonicalize().unwrap());
        let cmd = system("cmd.exe");
        let folders = ["one", "two"].map(|name| dir.join(name));
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("own"), "x").unwrap();
        }
        let read = |mine: usize, theirs: usize| {
            let name = ["test-one", "test-two"][mine];
            run(Cage { name, program: &cmd, partner: None, folder: Some(&folders[mine]), online: true, blind: true }, &["/d", "/c", "type", folders[theirs].join("own").to_str().unwrap()])
        };
        assert!(read(0, 0).0 && read(1, 1).0);
        assert!(!read(0, 1).0 && !read(1, 0).0, "one network's folder was readable from another's sandbox");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_sealed_program_has_no_network_and_no_files() {
        let dir = crate::os::plain(crate::private::scratch("sealed").canonicalize().unwrap());
        std::fs::write(dir.join("secret"), "x").unwrap();
        let sealed = |program: &str, args: &[&str]| run(Cage { name: "test-sealed", program: &system(program), partner: None, folder: None, online: false, blind: false }, args);
        assert!(sealed("cmd.exe", &["/d", "/c", "echo", "hi"]).0, "programs run in it");
        assert!(!sealed("cmd.exe", &["/d", "/c", "type", dir.join("secret").to_str().unwrap()]).0, "a file was readable");
        let web = sealed("curl.exe", &["-sS", "--max-time", "5", "https://1.1.1.1/"]);
        assert!(!web.0 && web.1.starts_with("curl:"), "the network was reachable: {web:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_command_is_quoted_the_way_windows_takes_it_apart() {
        let line = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            String::from_utf16(&command_line(Path::new(r"C:\a b\c.exe"), &args)).unwrap()
        };
        assert_eq!(line(&["-a", "x y", r#"a"b"#, r"C:\an end\"]), "\"C:\\a b\\c.exe\" -a \"x y\" \"a\\\"b\" \"C:\\an end\\\\\"\0");
    }
}
