package main

import (
	"encoding/json"
	"slices"
	"strings"

	"go.mau.fi/whatsmeow/proto/waAICommonDeprecated"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"still/pipe"
)

const unreadable = "something still cannot show, open it on your phone"

// WhatsApp gives Meta AI and its characters two addresses each: a number, and a
// newer bot id. still files a chat under the number and writes to the bot id.
func botNumber(jid types.JID) types.JID {
	if number, ok := types.BotJIDMap[jid]; ok {
		return number
	}
	return jid
}

func botAddress(jid types.JID) types.JID {
	for bot, number := range types.BotJIDMap {
		if number == jid {
			return bot
		}
	}
	return jid
}

// botName is for a bot WhatsApp sent no name for. Other people get "".
func botName(jid types.JID) string {
	switch {
	case botNumber(jid) == types.MetaAIJID, jid == types.MetaAISideChatJID:
		return "Meta AI"
	case jid.IsBot():
		return "AI character"
	}
	return ""
}

// stream says which message a piece of a bot's answer belongs to, and how new
// the piece is. A bot sends its answer many times over, longer each time, and
// still keeps the newest. 0 is an ordinary message.
func stream(info types.MessageInfo) (id types.MessageID, newness int64) {
	bot := info.MsgBotInfo
	// Anyone could claim to be updating a message. Only bots may.
	if !info.Sender.IsBot() || bot.EditTargetID == "" || bot.EditType == types.EditTypeFirst {
		return info.ID, 0
	}
	return bot.EditTargetID, max(1, bot.EditSenderTimestampMS.UnixMilli())
}

// missedAnswer stands in for an answer this device has no key for. The key is
// in the question, so it is missing when the question never came here.
func missedAnswer(evt *events.UndecryptableMessage, r resolver) object {
	if evt.DecryptFailMode == events.DecryptFailHide {
		return nil
	}
	out := convert(&events.Message{Info: evt.Info, Message: &waE2E.Message{}}, r)
	if out != nil {
		out["content"] = object{"msgtype": "m.notice", "body": "an AI answer this computer cannot unlock, open it on your phone"}
	}
	return out
}

// richText is the words of an AI answer. Pictures in it are links to Meta's
// servers, which never leave the bridge.
func richText(m *waE2E.AIRichResponseMessage) string {
	var parts []string
	add := func(part string) {
		if part = strings.TrimSpace(part); part != "" {
			parts = append(parts, part)
		}
	}
	const picture = "[picture, open it on your phone]"
	for _, sub := range m.GetSubmessages() {
		switch sub.GetMessageType() {
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_CODE:
			var code strings.Builder
			for _, block := range sub.GetCodeMetadata().GetCodeBlocks() {
				code.WriteString(block.GetCodeContent())
			}
			add(code.String())
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_TABLE:
			add(sub.GetTableMetadata().GetTitle())
			var rows []string
			for _, row := range sub.GetTableMetadata().GetRows() {
				rows = append(rows, strings.Join(row.GetItems(), " | "))
			}
			add(strings.Join(rows, "\n"))
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_LATEX:
			if text := sub.GetLatexMetadata().GetText(); text != "" {
				add(text)
				break
			}
			for _, formula := range sub.GetLatexMetadata().GetExpressions() {
				add(formula.GetLatexExpression())
			}
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_MAP:
			for _, place := range sub.GetMapMetadata().GetAnnotations() {
				add(strings.TrimSpace(place.GetTitle() + "\n" + place.GetBody()))
			}
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_CONTENT_ITEMS:
			for _, item := range sub.GetContentItemsMetadata().GetItemsMetadata() {
				add(item.GetReelItem().GetTitle())
			}
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_INLINE_IMAGE:
			add(sub.GetImageMetadata().GetImageText())
			add(picture)
		case waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_GRID_IMAGE,
			waAICommonDeprecated.AIRichResponseSubMessageType_AI_RICH_RESPONSE_DYNAMIC:
			add(picture)
		default:
			add(sub.GetMessageText())
		}
	}
	if len(parts) == 0 {
		// The newer form of the same answer, as JSON with no published shape.
		var answer any
		if json.Unmarshal(m.GetUnifiedResponse().GetData(), &answer) == nil {
			unifiedText(answer, add)
		}
	}
	return strings.Join(parts, "\n\n")
}

// richSpots is where the places in an AI answer are.
func richSpots(m *waE2E.AIRichResponseMessage) (spots []string) {
	for _, sub := range m.GetSubmessages() {
		for _, at := range sub.GetMapMetadata().GetAnnotations() {
			if at := pipe.Geo(at.GetLatitude(), at.GetLongitude()); at != "" && len(spots) < 30 {
				spots = append(spots, at)
			}
		}
	}
	return spots
}

func unifiedText(value any, add func(string)) {
	switch value := value.(type) {
	case []any:
		for _, item := range value {
			unifiedText(item, add)
		}
	case map[string]any:
		kind, _ := value["__typename"].(string)
		if text, ok := value["text"].(string); ok && strings.Contains(kind, "Text") {
			add(text)
			return
		}
		var keys []string
		for key := range value {
			keys = append(keys, key)
		}
		slices.Sort(keys)
		for _, key := range keys {
			unifiedText(value[key], add)
		}
	}
}

// businessText is the words of the messages shops, banks, and bots send with
// buttons, and of the answers to them. The buttons themselves stay on the phone.
func businessText(msg *waE2E.Message) (string, *waE2E.ContextInfo) {
	lines := func(all ...string) string {
		return strings.Join(slices.DeleteFunc(all, func(line string) bool { return strings.TrimSpace(line) == "" }), "\n")
	}
	template := msg.GetTemplateMessage()
	if template == nil {
		template = msg.GetHighlyStructuredMessage().GetHydratedHsm()
	}
	switch {
	case template != nil:
		m := template.GetHydratedTemplate()
		if m == nil {
			m = template.GetHydratedFourRowTemplate()
		}
		if m == nil {
			body := template.GetInteractiveMessageTemplate()
			return lines(body.GetHeader().GetTitle(), body.GetBody().GetText(), body.GetFooter().GetText()), template.GetContextInfo()
		}
		return lines(m.GetHydratedTitleText(), m.GetHydratedContentText(), m.GetHydratedFooterText()), template.GetContextInfo()
	case msg.GetButtonsMessage() != nil:
		m := msg.GetButtonsMessage()
		return lines(m.GetText(), m.GetContentText(), m.GetFooterText()), m.GetContextInfo()
	case msg.GetListMessage() != nil:
		m := msg.GetListMessage()
		return lines(m.GetTitle(), m.GetDescription(), m.GetFooterText()), m.GetContextInfo()
	case msg.GetInteractiveMessage() != nil:
		m := msg.GetInteractiveMessage()
		return lines(m.GetHeader().GetTitle(), m.GetHeader().GetSubtitle(), m.GetBody().GetText(), m.GetFooter().GetText()), m.GetContextInfo()
	case msg.GetTemplateButtonReplyMessage() != nil:
		m := msg.GetTemplateButtonReplyMessage()
		return m.GetSelectedDisplayText(), m.GetContextInfo()
	case msg.GetButtonsResponseMessage() != nil:
		m := msg.GetButtonsResponseMessage()
		return m.GetSelectedDisplayText(), m.GetContextInfo()
	case msg.GetListResponseMessage() != nil:
		m := msg.GetListResponseMessage()
		return lines(m.GetTitle(), m.GetDescription()), m.GetContextInfo()
	case msg.GetInteractiveResponseMessage() != nil:
		m := msg.GetInteractiveResponseMessage()
		return m.GetBody().GetText(), m.GetContextInfo()
	}
	return "", nil
}
