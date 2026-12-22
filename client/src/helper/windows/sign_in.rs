//! The network's own page, in a browser that forgets everything when it closes. Nothing is read
//! but the cookies `login.rs` names, and only once the page is past its questions.

use super::super::AGENT;
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller, ICoreWebView2CookieList, ICoreWebView2CookieManager, ICoreWebView2Environment,
    ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions, ICoreWebView2Settings4, ICoreWebView2_2, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
};
use webview2_com::{CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, GetCookiesCompletedHandler};
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_POINTER, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColorBrush, COLOR_WINDOW};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetTimer, SetWindowDisplayAffinity, SetWindowTextW, TranslateMessage, CW_USEDEFAULT, HMENU, IDC_ARROW, MSG, WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE,
    WM_CLOSE, WM_DESTROY, WM_SETFOCUS, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

/// The window, in the units a screen at normal size has.
const SIZE: (i32, i32) = (520, 760);

thread_local!(static VIEW: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) });

pub fn open(net: Net) -> Result<()> {
    let (site, start) = match net {
        Net::Messenger => ("facebook.com", "https://www.facebook.com/login"),
        Net::Instagram => ("instagram.com", "https://www.instagram.com/accounts/login/"),
        Net::WhatsApp | Net::Signal | Net::SimpleX => bail!("this network does not sign in in a browser"),
    };
    crate::os::jail::take_children_along()?;
    // SAFETY: the window and the browser are used on this thread only, and every text outlives its call.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let window = window()?;
        // The window closes when still does, or when still is done with it.
        let closes = window.0 as isize;
        std::thread::spawn(move || {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            let _ = PostMessageW(HWND(closes as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        });
        let folder = crate::os::sign_in_folder()?;
        let _ = std::fs::remove_dir_all(&folder);
        let (view, web) = browser(window, &folder)?;
        VIEW.set(Some(view.clone()));
        fit(window);
        let _ = view.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        web.Navigate(&HSTRING::from(start))?;
        let cookies: ICoreWebView2CookieManager = web.cast::<ICoreWebView2_2>()?.CookieManager()?;
        let login = wait(net, site, window, &web, &cookies)?;
        if let Some(login) = &login {
            println!("{login}");
        }
        VIEW.set(None);
        let _ = view.Close();
        if login.is_some() {
            let _ = DestroyWindow(window);
        }
    }
    Ok(())
}

unsafe fn window() -> Result<HWND> {
    // SAFETY: the class and its texts live as long as the program.
    unsafe {
        let me = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(act),
            hInstance: me.into(),
            lpszClassName: w!("still-sign-in"),
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            ..Default::default()
        };
        RegisterClassW(&class);
        let scale = |size: i32| size * GetDpiForSystem() as i32 / 96;
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("still: sign in"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(SIZE.0),
            scale(SIZE.1),
            HWND::default(),
            HMENU::default(),
            me,
            None,
        )?;
        // A password is typed here, so Windows keeps no picture of it.
        let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
        let _ = SetForegroundWindow(window);
        SetTimer(window, 1, 250, None);
        Ok(window)
    }
}

extern "system" fn act(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows calls this on the window's own thread.
    unsafe {
        match message {
            WM_SIZE => fit(window),
            WM_SETFOCUS => VIEW.with_borrow(|view| {
                if let Some(view) = view {
                    let _ = view.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }),
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(window, message, w, l),
        }
    }
    LRESULT(0)
}

/// The page fills the window.
fn fit(window: HWND) {
    let mut area = RECT::default();
    // SAFETY: the window is open, and this is its thread.
    unsafe {
        if GetClientRect(window, &mut area).is_ok() {
            VIEW.with_borrow(|view| view.as_ref().map(|view| view.SetBounds(area)));
        }
    }
}

/// A private browser: what the pages store is held in memory, and the folder it needs is deleted after.
unsafe fn browser(window: HWND, folder: &Path) -> Result<(ICoreWebView2Controller, ICoreWebView2)> {
    let bad = |err: webview2_com::Error| anyhow::anyhow!("the sign-in window did not open: {err:?}");
    let folder = HSTRING::from(folder);
    let (made, environment) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        // SAFETY: the folder's name outlives the call.
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None::<&ICoreWebView2EnvironmentOptions>, &handler).map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, environment| {
            error?;
            let _ = made.send(environment.ok_or_else(|| windows::core::Error::from(E_POINTER)));
            Ok(())
        }),
    )
    .map_err(bad)?;
    let environment: ICoreWebView2Environment = environment.recv()??;
    let environment: ICoreWebView2Environment10 = environment.cast()?;
    // SAFETY: COM objects made and used on this thread.
    unsafe {
        let options = environment.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(true)?;
        let (made, view) = mpsc::channel();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| environment.CreateCoreWebView2ControllerWithOptions(window, &options, &handler).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |error, view| {
                error?;
                let _ = made.send(view.ok_or_else(|| windows::core::Error::from(E_POINTER)));
                Ok(())
            }),
        )
        .map_err(bad)?;
        let view: ICoreWebView2Controller = view.recv()??;
        let web = view.CoreWebView2()?;
        let settings: ICoreWebView2Settings4 = web.Settings()?.cast()?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        // The bridge's own browser name, checked again, so the site sees one browser from login on.
        if let Some(agent) = std::env::var(AGENT).ok().and_then(|name| crate::login::agent(&name)) {
            settings.SetUserAgent(&HSTRING::from(agent))?;
        }
        Ok((view, web))
    }
}

/// Runs the window until the person closes it, or the login is there.
unsafe fn wait(net: Net, site: &'static str, window: HWND, web: &ICoreWebView2, cookies: &ICoreWebView2CookieManager) -> Result<Option<Value>> {
    let found: Rc<RefCell<Option<Value>>> = Rc::default();
    let busy = Rc::new(Cell::new(false));
    let mut looked = Instant::now();
    let mut message = MSG::default();
    // SAFETY: as in `open`.
    unsafe {
        while GetMessageW(&mut message, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
            if let Some(login) = found.borrow_mut().take() {
                return Ok(Some(login));
            }
            if looked.elapsed() < Duration::from_millis(500) || busy.get() {
                continue;
            }
            looked = Instant::now();
            let address = text(|to| web.Source(to));
            let (host, path) = parts(&address);
            // The address is the one thing that tells a real page from a copy.
            let _ = SetWindowTextW(window, &HSTRING::from(format!("still: sign in at {host}")));
            if !crate::login::past_questions(site, host, path) {
                continue;
            }
            busy.set(true);
            let (found, done) = (Rc::clone(&found), Rc::clone(&busy));
            let read = GetCookiesCompletedHandler::create(Box::new(move |error, all| {
                if error.is_ok() && let Some(all) = all {
                    *found.borrow_mut() = crate::login::pick(net, &ours(site, &all));
                }
                done.set(false);
                Ok(())
            }));
            // None means the cookies of every site, so the site's own are taken out of them here.
            if cookies.GetCookies(PCWSTR::null(), &read).is_err() {
                busy.set(false);
            }
        }
    }
    Ok(None)
}

unsafe fn ours(site: &str, all: &ICoreWebView2CookieList) -> Vec<(String, String)> {
    // SAFETY: the list lives as long as this call.
    unsafe {
        let mut count = 0;
        let _ = all.Count(&mut count);
        (0..count)
            .filter_map(|at| all.GetValueAtIndex(at).ok())
            .filter(|cookie| crate::login::belongs(site, text(|to| cookie.Domain(to)).trim_start_matches('.')))
            .map(|cookie| (text(|to| cookie.Name(to)), text(|to| cookie.Value(to))))
            .collect()
    }
}

/// A text the browser hands over, which has to be freed.
unsafe fn text(get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut text = PWSTR::null();
    if get(&mut text).is_err() || text.is_null() {
        return String::new();
    }
    // SAFETY: the browser made it with a zero at the end, and it is freed once.
    unsafe {
        let said = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.as_ptr().cast()));
        said
    }
}

/// The site and the page of an https address. Any other address has neither.
fn parts(address: &str) -> (&str, &str) {
    let Some(rest) = address.strip_prefix("https://") else { return ("", "") };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, rest) = rest.split_at(end);
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split(':').next().unwrap_or("");
    (host, rest.split(['?', '#']).next().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_names_its_real_site() {
        assert_eq!(parts("https://www.facebook.com/checkpoint/?next=x"), ("www.facebook.com", "/checkpoint/"));
        assert_eq!(parts("https://www.facebook.com@bad.example:8/x"), ("bad.example", "/x"));
        assert_eq!(parts("https://instagram.com"), ("instagram.com", ""));
        assert_eq!((parts("http://www.facebook.com/"), parts("about:blank")), (("", ""), ("", "")));
    }
}
