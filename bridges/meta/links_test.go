package meta

import "testing"

func TestLinksToPlaces(t *testing.T) {
	const want = "geo:51.500000,-0.070000"
	for link, want := range map[string]string{
		"51.5,-0.07": want, "51.5, -0.07": want, "messenger://location_share?lat=51.5&long=-0.07": want,
		"https://maps.google.com/?q=51.5,-0.07": want, "https://maps.apple.com/?ll=51.5,-0.07&q=x": want,
		"https://l.facebook.com/l.php?u=https%3A%2F%2Fwww.google.com%2Fmaps%2Fsearch%2F%3Fquery%3D51.5%2C-0.07": want,
		"https://evil.example/?q=51.5,-0.07": "", "https://maps.google.com/?q=cafe": "", "91,5": "", "": "", "NaN,1": "",
	} {
		if got := Spot(link); got != want {
			t.Error(link, got)
		}
	}
	if Link("https://l.facebook.com/l.php?u=https%3A%2F%2Fa.example%2Fb") != "https://a.example/b" || Link("fb://x") != "" || Link("javascript:1") != "" {
		t.Error("links")
	}
	if !Story("https://www.instagram.com/stories/ann/1") || !Story("https://facebook.com/story.php?id=1") || Story("https://www.instagram.com/reel/a/") {
		t.Error("stories")
	}
}
