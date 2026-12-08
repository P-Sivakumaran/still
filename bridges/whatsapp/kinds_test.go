package main

import (
	"strings"
	"testing"

	"go.mau.fi/whatsmeow/proto/waAICommonDeprecated"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"google.golang.org/protobuf/proto"
)

// Every kind of message a person can be sent shows up as something, and none
// of them takes a key or an address out of the bridge.
func TestEveryKindIsShown(t *testing.T) {
	s := proto.String
	image := &waE2E.ImageMessage{URL: s("https://mmg.example/x"), DirectPath: s("/v/x"), MediaKey: []byte("MEDIAKEY"), FileEncSHA256: []byte("E"), JPEGThumbnail: []byte("THUMB")}
	lat, lon := proto.Float64(51.5055), proto.Float64(-0.0754)
	spot := &waE2E.LocationMessage{DegreesLatitude: lat, DegreesLongitude: lon, Name: s("Tower Bridge"), Address: s("London"), JPEGThumbnail: []byte("THUMB")}
	card := &waE2E.ContactMessage{DisplayName: s("Ann"), Vcard: s("BEGIN:VCARD\r\nFN:Ann\r\nitem1.TEL;waid=44123:+44 123\r\nPHOTO;BASE64:AAAA\r\nEND:VCARD")}
	poll := &waE2E.PollCreationMessage{Name: s("Tea?"), Options: []*waE2E.PollCreationMessage_Option{{OptionName: s("yes")}, {OptionName: s("no")}}}
	wrap := func(m *waE2E.Message) *waE2E.FutureProofMessage { return &waE2E.FutureProofMessage{Message: m} }
	album := &waE2E.MessageContextInfo{MessageAssociation: &waE2E.MessageAssociation{AssociationType: waE2E.MessageAssociation_MEDIA_ALBUM.Enum()}}
	file := func(mime string) *waE2E.Message {
		return &waE2E.Message{DocumentMessage: &waE2E.DocumentMessage{FileName: s("a.bin"), Mimetype: s(mime), MediaKey: []byte("MEDIAKEY"), DirectPath: s("/v/x"), JPEGThumbnail: []byte("THUMB")}}
	}
	for name, c := range map[string]struct {
		msg  *waE2E.Message
		want []string
	}{
		"place":       {&waE2E.Message{LocationMessage: spot}, []string{"m.location", "geo:51.505500,-0.075400", "Tower Bridge\\nLondon", "VEhVTUI="}},
		"no place":    {&waE2E.Message{LocationMessage: &waE2E.LocationMessage{}}, []string{"m.location", `"body":"location"`}},
		"live":        {&waE2E.Message{LiveLocationMessage: &waE2E.LiveLocationMessage{DegreesLatitude: lat, DegreesLongitude: lon, JPEGThumbnail: []byte("THUMB")}}, []string{"m.location", "live location", "geo:51", "VEhVTUI="}},
		"event":       {&waE2E.Message{EventMessage: &waE2E.EventMessage{Name: s("Picnic"), StartTime: proto.Int64(1800000000), Location: spot}}, []string{"event: Picnic", "2027", "geo:51"}},
		"plain event": {&waE2E.Message{EventMessage: &waE2E.EventMessage{Name: s("Picnic")}}, []string{"m.text", "event: Picnic"}},
		"contact":     {&waE2E.Message{ContactMessage: card}, []string{"contact: Ann\\n+44 123"}},
		"contacts":    {&waE2E.Message{ContactsArrayMessage: &waE2E.ContactsArrayMessage{Contacts: []*waE2E.ContactMessage{card, card}}}, []string{"+44 123\\ncontact: Ann"}},
		"poll 1":      {&waE2E.Message{PollCreationMessage: poll}, []string{"poll: Tea?\\n- yes\\n- no"}},
		"poll 4":      {&waE2E.Message{PollCreationMessageV4: wrap(&waE2E.Message{PollCreationMessageV3: poll})}, []string{"poll: Tea?"}},
		"poll 5":      {&waE2E.Message{PollCreationMessageV5: poll}, []string{"poll: Tea?"}},
		"poll 6":      {&waE2E.Message{PollCreationMessageV6: poll}, []string{"poll: Tea?"}},
		"album photo": {&waE2E.Message{AssociatedChildMessage: wrap(&waE2E.Message{ImageMessage: image}), MessageContextInfo: album}, []string{"m.image"}},
		"photo file":  {file("image/jpeg"), []string{"m.image", "a.bin", "VEhVTUI="}},
		"video file":  {file("video/mp4"), []string{"m.video"}},
		"song file":   {file("audio/mpeg"), []string{"m.audio"}},
		"pdf":         {file("application/pdf"), []string{"m.file", "VEhVTUI="}},
		"lottie":      {&waE2E.Message{StickerMessage: &waE2E.StickerMessage{IsLottie: proto.Bool(true), PngThumbnail: []byte("THUMB")}}, []string{"m.sticker", "animated sticker", "VEhVTUI="}},
		"invite":      {&waE2E.Message{GroupInviteMessage: &waE2E.GroupInviteMessage{GroupName: s("Climbers"), InviteCode: s("MEDIAKEY")}}, []string{"invite to Climbers"}},
		"event card":  {&waE2E.Message{EventInviteMessage: &waE2E.EventInviteMessage{EventTitle: s("Picnic")}}, []string{"event: Picnic"}},
		"order":       {&waE2E.Message{OrderMessage: &waE2E.OrderMessage{OrderTitle: s("Shop"), ItemCount: proto.Int32(2)}}, []string{"order: Shop", "2 items"}},
		"product": {&waE2E.Message{ProductMessage: &waE2E.ProductMessage{Product: &waE2E.ProductMessage_ProductSnapshot{ProductImage: image, Title: s("Mug"),
			PriceAmount1000: proto.Int64(9500), CurrencyCode: s("EUR")}}}, []string{"m.image", "Mug\\n9.50 EUR"}},
		"pack":    {&waE2E.Message{StickerPackMessage: &waE2E.StickerPackMessage{Name: s("Cats")}}, []string{"sticker pack: Cats"}},
		"call":    {&waE2E.Message{ScheduledCallCreationMessage: &waE2E.ScheduledCallCreationMessage{Title: s("Sync")}}, []string{"call planned: Sync"}},
		"where":   {&waE2E.Message{RequestLocationMessage: &waE2E.RequestLocationMessage{}}, []string{"asks where you are"}},
		"pay":     {&waE2E.Message{RequestPaymentMessage: &waE2E.RequestPaymentMessage{}}, []string{"payment"}},
		"instant": {&waE2E.Message{InstantImageMessage: image}, []string{"m.text", "instant"}},
		"shop photo": {&waE2E.Message{TemplateMessage: &waE2E.TemplateMessage{Format: &waE2E.TemplateMessage_HydratedFourRowTemplate_{HydratedFourRowTemplate: &waE2E.TemplateMessage_HydratedFourRowTemplate{
			HydratedContentText: s("Your parcel"), Title: &waE2E.TemplateMessage_HydratedFourRowTemplate_ImageMessage{ImageMessage: image}}}}}, []string{"m.image", "Your parcel"}},
		"map answer": {&waE2E.Message{RichResponseMessage: &waE2E.AIRichResponseMessage{Submessages: []*waAICommonDeprecated.AIRichResponseSubMessage{{
			MessageType: waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_MAP.Enum(),
			MapMetadata: &waAICommonDeprecated.AIRichResponseMapMetadata{Annotations: []*waAICommonDeprecated.AIRichResponseMapMetadata_AIRichResponseMapAnnotation{{Latitude: lat, Longitude: lon, Title: s("Cafe")}}},
		}}}}, []string{"Cafe", `"still.places":["geo:51.505500,-0.075400"]`}},
	} {
		evt := message("A", c.msg)
		text := dump(t, convert(evt, plain{}))
		for _, want := range c.want {
			if !strings.Contains(text, want) {
				t.Errorf("%s: no %q in %s", name, want, text)
			}
		}
		for _, leak := range []string{"mmg.example", "/v/x", "TUVESUFLRVk", "MEDIAKEY"} {
			if strings.Contains(text, leak) {
				t.Errorf("%s leaked %s", name, leak)
			}
		}
		if strings.Contains(text, "m.image") && attachment(evt) == nil {
			t.Errorf("%s: a photo with no key cannot be opened", name)
		}
		once := message("B", c.msg)
		once.IsViewOnce = true
		if text := dump(t, convert(once, plain{})); strings.Contains(text, "VEhVTUI=") || strings.Contains(text, "geo:") && name != "map answer" {
			t.Errorf("%s: view-once left the bridge: %s", name, text)
		}
	}
	again := &waE2E.Message{AssociatedChildMessage: wrap(&waE2E.Message{ImageMessage: image}),
		MessageContextInfo: &waE2E.MessageContextInfo{MessageAssociation: &waE2E.MessageAssociation{AssociationType: waE2E.MessageAssociation_HD_IMAGE_DUAL_UPLOAD.Enum()}}}
	if convert(message("C", again), plain{}) != nil {
		t.Error("the second copy of a photo is not a second photo")
	}
}
