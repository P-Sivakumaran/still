package meta

import (
	"net/url"
	"strconv"
	"strings"

	"still/pipe"
)

// Link is a web address without Facebook's redirect around it, or nothing.
func Link(link string) string {
	parsed, err := url.Parse(link)
	if err == nil && parsed.Path == "/l.php" {
		link = parsed.Query().Get("u")
		parsed, err = url.Parse(link)
	}
	if err != nil || parsed.Scheme != "https" || parsed.Host == "" {
		return ""
	}
	return link
}

// Held says whether a file is on Meta's servers, so it can be downloaded.
func Held(link string) bool {
	parsed, err := url.Parse(link)
	return err == nil && Ours(parsed)
}

// Story says whether a link is to a story. Those go away after a day, so no
// picture of one is kept.
func Story(link string) bool {
	parsed, err := url.Parse(link)
	return err == nil && (strings.HasPrefix(parsed.Path, "/stories/") || strings.HasPrefix(parsed.Path, "/story"))
}

// Spot is a place as geo:, from "51.5,-0.07", Messenger's own link, or a link
// to a map. It is empty for anything else. Nothing is looked up.
func Spot(link string) string {
	if at := pair(link); at != "" {
		return at
	}
	if web := Link(link); web != "" {
		link = web
	}
	parsed, err := url.Parse(link)
	if err != nil {
		return ""
	}
	asked := parsed.Query()
	host := strings.TrimPrefix(parsed.Hostname(), "www.")
	switch {
	case parsed.Scheme == "messenger" && host == "location_share":
		return pair(asked.Get("lat") + "," + asked.Get("long"))
	case parsed.Scheme == "https" && (host == "maps.apple.com" || host == "maps.google.com" || host == "google.com" && strings.HasPrefix(parsed.Path, "/maps")):
		for _, name := range []string{"ll", "q", "query"} {
			if at := pair(asked.Get(name)); at != "" {
				return at
			}
		}
	}
	return ""
}

func pair(words string) string {
	north, east, _ := strings.Cut(words, ",")
	lat, err := strconv.ParseFloat(strings.TrimSpace(north), 64)
	lon, also := strconv.ParseFloat(strings.TrimSpace(east), 64)
	if err != nil || also != nil {
		return ""
	}
	return pipe.Geo(lat, lon)
}
