package pipe

import (
	"fmt"
	"math"
	"strings"
)

// Geo is empty for a place that is not on Earth, or was left out.
func Geo(lat, lon float64) string {
	if math.IsNaN(lat) || math.IsNaN(lon) || math.Abs(lat) > 90 || math.Abs(lon) > 180 || (lat == 0 && lon == 0) {
		return ""
	}
	return fmt.Sprintf("geo:%f,%f", lat, lon)
}

// FileKind shows a photo, video, or song that was sent as a file as what it is.
func FileKind(mime string) string {
	mime, _, _ = strings.Cut(strings.ToLower(mime), ";")
	switch strings.TrimSpace(mime) {
	case "image/jpeg", "image/png", "image/webp", "image/gif":
		return "m.image"
	case "video/mp4", "video/quicktime", "video/webm", "video/x-matroska", "video/3gpp":
		return "m.video"
	}
	if strings.HasPrefix(mime, "audio/") {
		return "m.audio"
	}
	return "m.file"
}

// Contact is a name and the numbers on the card. Photos and addresses stay behind.
func Contact(name, card string) string {
	lines := []string{"contact: " + name}
	for _, line := range strings.Split(strings.ReplaceAll(card, "\r", ""), "\n") {
		field, value, ok := strings.Cut(line, ":")
		field, _, _ = strings.Cut(strings.ToUpper(field), ";")
		if _, after, dotted := strings.Cut(field, "."); dotted {
			field = after
		}
		if value = strings.TrimPrefix(strings.TrimSpace(value), "tel:"); ok && value != "" && (field == "TEL" || field == "EMAIL") && len(lines) < 6 {
			lines = append(lines, value)
		}
	}
	return strings.Join(lines, "\n")
}
