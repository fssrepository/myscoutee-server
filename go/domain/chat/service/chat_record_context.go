package service

import (
	"cmp"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
)

type chatOwnerParts struct{ kind, event, sub, group string }

func ownerParts(chat *api.Chat) chatOwnerParts {
	key := chatOwnerParts{kind: memberOwner(chat)}
	if key.kind == "" {
		return key
	}
	owner := strings.TrimSpace(chat.OwnerID)
	var ids []string
	for _, s := range strings.Split(owner, ":") {
		if id := strings.TrimSpace(s); id != "" {
			ids = append(ids, id)
		}
	}
	key.event = strings.TrimSpace(chat.EventID)
	switch key.kind {
	case "group":
		key.sub, key.group = strings.TrimSpace(chat.SubEventID), strings.TrimSpace(chat.GroupID)
		if len(ids) > 0 {
			key.event = cmp.Or(key.event, ids[0])
		}
		if len(ids) > 1 {
			key.sub = cmp.Or(key.sub, ids[1])
		}
		if len(ids) > 2 {
			key.group = cmp.Or(key.group, strings.Join(ids[2:], ":"))
		}
	case "subEvent":
		key.sub = strings.TrimSpace(chat.SubEventID)
		if len(ids) > 1 {
			key.event = cmp.Or(key.event, ids[0])
			key.sub = cmp.Or(key.sub, strings.Join(ids[1:], ":"))
		} else {
			key.sub = cmp.Or(key.sub, owner)
		}
	case "event":
		key.event = cmp.Or(key.event, owner)
	}
	return key
}
