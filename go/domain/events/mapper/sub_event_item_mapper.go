package mapper

import (
	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-server/go/common/dto"
)

func SubEventItem(row bson.M) (dto.SubEventItem, error) {
	var item dto.SubEventItem
	encoded, err := bson.Marshal(row)
	if err == nil {
		err = bson.Unmarshal(encoded, &item)
	}
	item.GroupsCount, item.RuntimeKind, item.EventID = nil, nil, nil
	if item.Groups == nil {
		item.Groups = []dto.SubEventGroupItem{}
	}
	return item, err
}
