package config

import (
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	contacts "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	chatmessages "github.com/fssrepository/myscoutee-server/go/domain/chat/api"
	chataccess "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
)

func Presentation() chats.Presentation {
	return chats.Presentation{PresentPage: chataccess.PresentPage, Moderate: chataccess.CanModerate, SystemText: chatmessages.SystemText, Channels: chataccess.Channels, MemberPage: chataccess.Members, Counters: profile.ChatCounters, Restrict: chataccess.Allows, SavedContacts: contacts.SavedContacts}
}
