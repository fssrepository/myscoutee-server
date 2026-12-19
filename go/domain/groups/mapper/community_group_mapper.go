package mapper

import (
	"crypto/sha256"
	"fmt"
	profileapi "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"strings"

	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Bucket(m bson.M) string {
	switch m["status"] {
	case "accepted":
		if m["role"] == "Admin" {
			return "hosting"
		}
		return "participation"
	case "pending":
		if m["requestKind"] == "invite" {
			return "invitations"
		}
		return "pending"
	case "blocked":
		return "trash"
	case "deleted":
		if m["requestKind"] == nil && m["communityAction"] == "remove" && m["userId"] == m["communityActor"] {
			return "trash"
		}
	}
	return ""
}

func Visible(g, m bson.M) bool {
	if g["lifecycleStatus"] == "deleted" {
		return false
	}
	if m["status"] == "accepted" || m["status"] == "pending" {
		return true
	}
	return g["lifecycleStatus"] != "under-review" && g["visibility"] != "invitation" && (g["moderationStatus"] == nil || g["moderationStatus"] == "accepted")
}

func policy(g bson.M) any {
	p, ok := g["policy"].(bson.M)
	if !ok {
		return nil
	}
	out := bson.M{"workspace": p["workspace"] == true, "enabled": p["enabled"] == true, "requiredFields": p["requiredFields"], "policiesEnabled": p["policiesEnabled"], "policies": nil}
	if values, ok := p["policies"].(bson.A); ok {
		items := bson.A{}
		for _, v := range values {
			item, _ := v.(bson.M)
			items = append(items, bson.M{"id": item["id"], "title": item["title"], "description": item["description"], "required": item["required"]})
		}
		out["policies"] = items
	}
	return out
}

func Workspace(g, m, profile bson.M) bson.M {
	kind := g["groupType"]
	if kind != "work" && kind != "community" {
		kind = "dating"
	}
	updates, moderation, attention := 0, 0, 0
	var revision any = 0
	if m["status"] == "accepted" || m["status"] == "pending" {
		updates = accounts.Count(m["communityUpdates"]) + pending(g, m)
		if m["status"] == "accepted" {
			attention = profiles.Attention(profile)
			if m["role"] == "Admin" {
				moderation = accounts.Count(g["moderationPending"])
				if v := g["moderationQueueRevision"]; v != nil {
					revision = v
				}
			}
		}
	}
	return bson.M{"groupId": g["_id"], "profileId": profile["userId"], "name": g["name"], "role": m["role"], "activity": attention + updates + moderation, "policy": policy(g), "moderationPending": moderation, "moderationQueueRevision": revision, "category": g["category"], "membershipStatus": m["status"], "membersActivity": updates, "requestKind": m["requestKind"], "groupType": kind}
}

func pending(g, m bson.M) int {
	switch Bucket(m) {
	case "hosting":
		return accounts.Count(g["pendingMembers"])
	case "invitations":
		return 1
	}
	return 0
}

type Members struct {
	Accepted int
	HasAdmin bool
}

func Group(g, owner, viewer, m, profile bson.M, members Members, counters bson.M) bson.M {
	row := Workspace(g, m, profile)
	delete(row, "groupId")
	delete(row, "profileId")
	row["id"] = g["_id"]
	for _, key := range []string{"ownerUserId", "description", "imageUrl", "visibility", "createdAtIso", "updatedAtIso", "version", "moderationStatus", "lifecycleStatus"} {
		row[key] = g[key]
	}
	row["ownerName"] = owner["name"]
	if owner == nil {
		row["ownerName"] = ""
	}
	row["ownerAvatarUrl"] = nil
	if images, ok := owner["images"].(bson.A); ok && len(images) > 0 {
		row["ownerAvatarUrl"] = images[0]
	}
	row["hideMembers"] = g["hideMembers"] == true
	row["organizerOnly"] = m["organizerOnly"] == true
	row["acceptedMembers"] = members.Accepted
	row["pendingMembers"] = pending(g, m)
	row["distanceKm"] = profileapi.Distance(owner, viewer)
	row["canTakeOver"] = g["lifecycleStatus"] == "under-review" && m["status"] == "accepted" && (m["role"] == "Admin" || !members.HasAdmin)
	row["canRestoreGroup"] = g["lifecycleStatus"] == "deleted" && m["status"] == "deleted" && Bucket(m) == "trash" && m["role"] == "Admin"
	row["menuCounters"] = counters
	row["revision"] = revision(row)
	return row
}

func Summary(row bson.M) bson.M {
	delete(row, "description")
	delete(row, "policy")
	delete(row, "menuCounters")
	return row
}

// The client keeps the Java record digest across deployments.
func revision(row bson.M) string {
	return fmt.Sprintf("%x", sha256.Sum256([]byte(record("Group", "id ownerUserId ownerName ownerAvatarUrl name description imageUrl category visibility hideMembers policy createdAtIso updatedAtIso version role membershipStatus requestKind organizerOnly acceptedMembers pendingMembers activity distanceKm moderationStatus moderationPending moderationQueueRevision membersActivity lifecycleStatus canTakeOver canRestoreGroup groupType menuCounters", row))))
}

func record(name, fields string, data bson.M) string {
	items := []string{}
	for _, k := range strings.Fields(fields) {
		items = append(items, k+"="+value(data[k]))
	}
	return name + "[" + strings.Join(items, ", ") + "]"
}

func value(v any) string {
	switch x := v.(type) {
	case nil:
		return "null"
	case float64:
		return fmt.Sprintf("%.1f", x)
	case bson.A:
		items := make([]string, len(x))
		for i, entry := range x {
			items[i] = value(entry)
		}
		return "[" + strings.Join(items, ", ") + "]"
	case bson.M:
		if _, ok := x["workspace"]; ok {
			return record("GroupPolicy", "workspace enabled requiredFields policiesEnabled policies", x)
		}
		if _, ok := x["id"]; ok {
			return record("PolicyItemDto", "id title description required", x)
		}
		items := []string{}
		for _, bucket := range strings.Fields("hosting participation pending invitations trash") {
			k := "groups_" + bucket
			if n, ok := x[k]; ok {
				items = append(items, k+"="+value(n))
			}
		}
		return "{" + strings.Join(items, ", ") + "}"
	}
	return fmt.Sprint(v)
}

func Member(m, user bson.M, actor string) bson.M {
	var avatar any
	if images, ok := user["images"].(bson.A); ok && len(images) > 0 {
		avatar = images[0]
	}
	id := m["_id"]
	if oid, ok := id.(bson.ObjectID); ok {
		id = oid.Hex()
	}
	entry := bson.M{"id": id, "userId": m["userId"], "statusText": "", "avatarUrl": avatar, "profile": nil, "involvements": bson.A{},
		"revision": m["updatedDate"], "invitedByActiveUser": actor == m["invitedByUserId"], "organizerOnly": m["organizerOnly"] == true, "votingEligible": m["votingEligible"] == true,
		"attendanceStatus": nil, "checkedInAtIso": nil, "checkedInByUserId": nil, "checkedInTicketId": nil}
	for _, key := range []string{"name", "initials", "gender", "city"} {
		entry[key] = user[key]
	}
	for _, key := range []string{"role", "status", "pendingSource", "requestKind", "invitedByUserId", "metAtIso", "actionAtIso", "metWhere", "managerGrantedByUserId"} {
		entry[key] = m[key]
	}
	return entry
}
