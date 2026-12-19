package security

import (
	"context"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

func workspaceEvent(ctx context.Context, db *mongo.Database, id, workspace string) (bson.M, error) {
	var group any
	if workspace != "" {
		group = workspace
	}
	records, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id, "workspaceGroupId": group}, options.Find().SetProjection(bson.M{"updatedDate": 1, "creatorUserId": 1, "admins": 1, "status": 1}))
	if err != nil {
		return nil, err
	}
	var preferred bson.M
	var stamp int64
	for _, row := range records {
		updated, _ := row["updatedDate"].(string)
		n := util.SortableDate(updated)
		if preferred == nil || n >= stamp {
			preferred = row
			stamp = n
		}
	}
	return preferred, nil
}

func CanManageMembers(ctx context.Context, db *mongo.Database, kind, id, actor, workspace string) (bool, error) {
	if id == "" || actor == "" {
		return false, nil
	}
	roles := []string{"Admin", "Manager"}
	if kind == "event" {
		roles = roles[:1]
		preferred, err := workspaceEvent(ctx, db, id, workspace)
		if err != nil {
			return false, err
		}
		if preferred["creatorUserId"] == actor || slices.Contains(accounts.ProfileStrings(preferred["admins"]), actor) {
			return true, nil
		}
	}
	row, err := store.One[bson.M](db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": kind, "ownerId": id, "userId": actor}))
	if err != nil || row == nil {
		return false, err
	}
	role, _ := (*row)["role"].(string)
	status, _ := (*row)["status"].(string)
	return strings.EqualFold(strings.TrimSpace(status), "accepted") && slices.Contains(roles, strings.TrimSpace(role)), nil
}

func CanManageEvent(ctx context.Context, db *mongo.Database, id string, user bson.M) (bool, error) {
	manage, _, _, err := eventMemberFacts(ctx, db, id, user)
	return manage, err
}

func Participation(ctx context.Context, db *mongo.Database, kind, id, uid string) (bool, string, error) {
	var member struct{ Status, Role string }
	err := db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": kind, "ownerId": id, "userId": uid}, options.FindOne().SetProjection(bson.M{"status": 1, "role": 1})).Decode(&member)
	if err != nil && err != mongo.ErrNoDocuments {
		return false, "", err
	}
	state := strings.ToLower(strings.TrimSpace(member.Status))
	return state == "a" || state == "accepted", strings.TrimSpace(member.Role), nil
}

func eventMemberFacts(ctx context.Context, db *mongo.Database, id string, user bson.M) (bool, bool, bool, error) {
	actor, _ := user["userId"].(string)
	workspace, _ := user["workspaceGroupId"].(string)
	if actor == "" || id == "" {
		return false, false, false, nil
	}
	accepted, role, err := Participation(ctx, db, "event", id, actor)
	if err != nil {
		return false, false, false, err
	}
	status, _ := user["status"].(string)
	profile, _ := user["profileStatus"].(string)
	active := !slices.Contains([]string{"B", "D", "I"}, strings.ToUpper(strings.TrimSpace(status))) && !slices.Contains([]string{"inactive", "blocked", "deleted"}, strings.TrimSpace(profile))
	manage, takeover := false, false
	if active {
		e, err := workspaceEvent(ctx, db, id, workspace)
		if err != nil {
			return false, false, false, err
		}
		owner := e != nil && (e["creatorUserId"] == actor || slices.Contains(accounts.ProfileStrings(e["admins"]), actor))
		manager := accepted && role == "Manager"
		manage = e != nil && (owner || manager || accepted && role == "Admin")
		takeover = e["status"] == "UR" && (owner || manager)
	}
	return manage, accepted, takeover, nil
}

func EventMemberAllowed(ctx context.Context, db *mongo.Database, key, id string, user bson.M) (bool, error) {
	actor, _ := user["userId"].(string)
	if actor == "" || id == "" {
		return false, nil
	}
	manage, accepted, takeover, err := eventMemberFacts(ctx, db, id, user)
	if err != nil {
		return false, err
	}
	return policy.Allows(ctx, db, key, actor, actor, id, map[string]bool{"actorCanManageEvent": manage, "actorCanTakeOverEvent": takeover, "acceptedParticipation": accepted})
}

func CanApplyEventMemberAction(ctx context.Context, db *mongo.Database, policyKey string, event bson.M, actor, target string, current bson.M) (bool, error) {
	id, _ := event["sourceId"].(string)
	workspace, _ := event["workspaceGroupId"].(string)
	manager, err := CanManageMembers(ctx, db, "event", id, actor, workspace)
	if err != nil {
		return false, err
	}
	protected := event["creatorUserId"] == target || current["status"] == "accepted" && current["role"] == "Admin"
	return policy.Allows(ctx, db, policyKey, actor, target, id, map[string]bool{
		"actorCanManageMembers": manager, "subjectIsNotProtectedMember": !protected, "pendingParticipation": current["status"] == "pending",
		"acceptedParticipation": current["status"] == "accepted", "disqualifiedParticipation": current["status"] == "disqualified",
	})
}
