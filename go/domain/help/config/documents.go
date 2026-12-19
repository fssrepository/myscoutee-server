package config

import (
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func Documents() help.Config {
	return help.Config{
		Languages: map[string]string{"en": "English", "hu": "Magyar", "de": "Deutsch", "es": "Español"},
		Groups:    groups.BaseIDs,
		Landing:   []string{"landing.home", "landing.guide", "landing.consent", "landing.setup", "landing.demo", "landing.auth", "landing.registration"},
	}
}
