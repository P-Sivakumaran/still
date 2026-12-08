package main

import (
	"fmt"
	"slices"
	"strings"
	"time"

	"go.mau.fi/whatsmeow/proto/waE2E"
	"google.golang.org/protobuf/proto"
	"still/pipe"
)

// unfold gives a message the shape the rest of the bridge reads. The caller
// keeps the result in evt.Message, so the words and the media key come from
// the same place.
func unfold(msg *waE2E.Message) *waE2E.Message {
	// The second copy of a photo or video, in another quality, is left out. A
	// piece of an album is a message like any other.
	if inner := msg.GetAssociatedChildMessage().GetMessage(); inner != nil {
		about := msg.GetMessageContextInfo().GetMessageAssociation()
		if about == nil {
			about = inner.GetMessageContextInfo().GetMessageAssociation()
		}
		if about.GetAssociationType() != waE2E.MessageAssociation_MEDIA_ALBUM {
			return msg
		}
		msg = inner
	}
	if inner := msg.GetPollCreationMessageV4().GetMessage(); inner != nil {
		msg = inner
	}
	if whole := withHeader(msg); whole != nil {
		return whole
	}
	return msg
}

type header interface {
	GetImageMessage() *waE2E.ImageMessage
	GetVideoMessage() *waE2E.VideoMessage
	GetDocumentMessage() *waE2E.DocumentMessage
	GetLocationMessage() *waE2E.LocationMessage
}

// withHeader turns a business message that opens with a photo, video, file, or
// place into that, with the words as its caption. It returns nil for others.
func withHeader(msg *waE2E.Message) *waE2E.Message {
	template := msg.GetTemplateMessage()
	if template == nil {
		template = msg.GetHighlyStructuredMessage().GetHydratedHsm()
	}
	var top header
	switch {
	case template.GetHydratedTemplate() != nil:
		top = template.GetHydratedTemplate()
	case template.GetHydratedFourRowTemplate() != nil:
		top = template.GetHydratedFourRowTemplate()
	case template.GetInteractiveMessageTemplate() != nil:
		top = template.GetInteractiveMessageTemplate().GetHeader()
	case msg.GetButtonsMessage() != nil:
		top = msg.GetButtonsMessage()
	case msg.GetInteractiveMessage() != nil:
		top = msg.GetInteractiveMessage().GetHeader()
	case msg.GetProductMessage().GetProduct().GetProductImage() != nil:
		m := msg.GetProductMessage()
		image := proto.Clone(m.GetProduct().GetProductImage()).(*waE2E.ImageMessage)
		image.Caption, image.ContextInfo = proto.String(productText(m)), m.GetContextInfo()
		return &waE2E.Message{ImageMessage: image}
	default:
		return nil
	}
	words, context := businessText(msg)
	switch {
	case top.GetImageMessage() != nil:
		m := proto.Clone(top.GetImageMessage()).(*waE2E.ImageMessage)
		m.Caption, m.ContextInfo = proto.String(words), context
		return &waE2E.Message{ImageMessage: m}
	case top.GetVideoMessage() != nil:
		m := proto.Clone(top.GetVideoMessage()).(*waE2E.VideoMessage)
		m.Caption, m.ContextInfo = proto.String(words), context
		return &waE2E.Message{VideoMessage: m}
	case top.GetDocumentMessage() != nil:
		m := proto.Clone(top.GetDocumentMessage()).(*waE2E.DocumentMessage)
		m.Caption, m.ContextInfo = proto.String(words), context
		return &waE2E.Message{DocumentMessage: m}
	case top.GetLocationMessage() != nil:
		m := proto.Clone(top.GetLocationMessage()).(*waE2E.LocationMessage)
		m.Comment, m.ContextInfo = proto.String(words), context
		return &waE2E.Message{LocationMessage: m}
	}
	return nil
}

func join(all ...string) string {
	return strings.Join(slices.DeleteFunc(all, func(line string) bool { return strings.TrimSpace(line) == "" }), "\n")
}

func place(lat, lon float64, words string) object {
	content := object{"msgtype": "m.location", "body": words}
	if at := pipe.Geo(lat, lon); at != "" {
		content["geo_uri"] = at
	}
	return content
}

func placeWords(m *waE2E.LocationMessage) string {
	name, address := m.GetName(), m.GetAddress()
	if strings.HasPrefix(address, name) {
		name = ""
	}
	words := join(name, address, m.GetComment())
	if words == "" {
		return "location"
	}
	return words
}

func price(amount int64, currency string) string {
	if amount <= 0 || currency == "" {
		return ""
	}
	return fmt.Sprintf("%.2f %s", float64(amount)/1000, currency)
}

func productText(m *waE2E.ProductMessage) string {
	p := m.GetProduct()
	return join(p.GetTitle(), price(p.GetPriceAmount1000(), p.GetCurrencyCode()), p.GetDescription(), m.GetBody(), m.GetFooter())
}

// when reads seconds, or milliseconds, in this Mac's time zone.
func when(stamp int64) string {
	if stamp <= 0 {
		return ""
	}
	if stamp > 1e11 {
		stamp /= 1000
	}
	return time.Unix(stamp, 0).Format("Mon 2 Jan 2006, 15:04")
}

// otherText is a line for what still can name but not open.
func otherText(msg *waE2E.Message) (string, *waE2E.ContextInfo) {
	const phone = "open it on your phone"
	polls := []*waE2E.PollCreationMessage{msg.GetPollCreationMessage(), msg.GetPollCreationMessageV2(), msg.GetPollCreationMessageV3(),
		msg.GetPollCreationMessageV5(), msg.GetPollCreationMessageV6()}
	for _, poll := range polls {
		if poll != nil {
			lines := []string{"poll: " + poll.GetName()}
			for _, option := range poll.GetOptions() {
				lines = append(lines, "- "+option.GetOptionName())
			}
			return join(append(lines, "vote on your phone")...), poll.GetContextInfo()
		}
	}
	switch {
	case msg.GetContactMessage() != nil:
		return pipe.Contact(msg.GetContactMessage().GetDisplayName(), msg.GetContactMessage().GetVcard()), msg.GetContactMessage().GetContextInfo()
	case msg.GetContactsArrayMessage() != nil:
		m := msg.GetContactsArrayMessage()
		var cards []string
		for _, card := range m.GetContacts() {
			cards = append(cards, pipe.Contact(card.GetDisplayName(), card.GetVcard()))
		}
		return join(cards...), m.GetContextInfo()
	case msg.GetEventInviteMessage() != nil:
		m := msg.GetEventInviteMessage()
		return join("event: "+m.GetEventTitle(), when(m.GetStartTime()), m.GetLocationName(), m.GetCaption(), m.GetCallLink()), m.GetContextInfo()
	case msg.GetGroupInviteMessage() != nil:
		m := msg.GetGroupInviteMessage()
		return join("invite to "+m.GetGroupName(), m.GetCaption(), "join on your phone"), m.GetContextInfo()
	case msg.GetProductMessage() != nil:
		return productText(msg.GetProductMessage()), msg.GetProductMessage().GetContextInfo()
	case msg.GetOrderMessage() != nil:
		m := msg.GetOrderMessage()
		return join("order: "+m.GetOrderTitle(), fmt.Sprintf("%d items", m.GetItemCount()), price(m.GetTotalAmount1000(), m.GetTotalCurrencyCode()), m.GetMessage()), m.GetContextInfo()
	case msg.GetStickerPackMessage() != nil:
		m := msg.GetStickerPackMessage()
		return join("sticker pack: "+m.GetName(), m.GetCaption(), phone), m.GetContextInfo()
	case msg.GetScheduledCallCreationMessage() != nil:
		m := msg.GetScheduledCallCreationMessage()
		return join("call planned: "+m.GetTitle(), when(m.GetScheduledTimestampMS())), nil
	case msg.GetRequestLocationMessage() != nil:
		return "asks where you are. answer on your phone", msg.GetRequestLocationMessage().GetContextInfo()
	case msg.GetMusicMessage() != nil:
		return "song, " + phone, msg.GetMusicMessage().GetContextInfo()
	case msg.GetInvoiceMessage() != nil:
		return join("invoice, "+phone, msg.GetInvoiceMessage().GetNote()), nil
	case msg.GetSendPaymentMessage() != nil, msg.GetRequestPaymentMessage() != nil, msg.GetPaymentInviteMessage() != nil, msg.GetSplitPaymentMessage() != nil:
		return "payment, " + phone, nil
	case msg.GetInstantImageMessage() != nil, msg.GetInstantVideoMessage() != nil:
		// These go away after a look, like view-once, so nothing of them is kept.
		return "instant, " + phone, nil
	}
	return "", nil
}
