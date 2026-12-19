package service

import (
	"context"
	"math"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	mediaapi "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var feedUUID = regexp.MustCompile("(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")

func feedCoordinate(value any) float64 {
	switch v := value.(type) {
	case float64:
		return v
	case int32:
		return float64(v)
	case int64:
		return float64(v)
	case int:
		return float64(v)
	}
	return math.NaN()
}

func feedPoint(user bson.M) (float64, float64, bool) {
	point, _ := user["locationCoordinates"].(bson.M)
	lat, lon := feedCoordinate(point["latitude"]), feedCoordinate(point["longitude"])
	return lat, lon, math.Abs(lat) <= 90 && math.Abs(lon) <= 180
}

func validFeedImage(ref, owner string) bool {
	path, query, ok := strings.Cut(ref, "?")
	if !ok || !strings.HasPrefix(query, "key=") || strings.ContainsAny(query, "&#") {
		return false
	}
	switch path {
	case "/api/media/private", "/api/media/public", "/media/private", "/media/public":
		key := mediaapi.ExtractKey(ref)
		if strings.HasPrefix(key, "images/"+owner+"/") || strings.HasPrefix(key, "private/images/"+owner+"/") {
			return mediaapi.ValidKey(key)
		}
		return mediaapi.PublicKey(key)
	}
	return false
}

func feedDetails(ctx context.Context, db *mongo.Database, user bson.M, req dto.FeedCreate) (bson.M, int) {
	if len(req.ImageURLs) < 1 || len(req.ImageURLs) > 5 {
		return nil, 400
	}
	seen := map[string]bool{}
	for _, image := range req.ImageURLs {
		if seen[image] || !validFeedImage(image, user["userId"].(string)) {
			return nil, 400
		}
		seen[image] = true
	}
	details, err := media.NormalizeImageDetails(req.ImageDetails, req.ImageURLs)
	if err != nil {
		return nil, 400
	}
	ids := make([]string, 0, len(req.ImageURLs))
	for _, url := range req.ImageURLs {
		event := details[url].Event
		if event == nil || event.ID == "" {
			return nil, 400
		}
		ids = append(ids, event.ID)
	}
	opts, err := events.FeedEventOptions(ctx, db, user, ids)
	if err != nil {
		return nil, 503
	}
	refs := make(map[string]*media.ImageEventReference, len(opts))
	for i := range opts {
		e := &opts[i].Event
		refs[e.ID] = e
	}
	for url, d := range details {
		linked := refs[d.Event.ID]
		if linked == nil {
			return nil, 400
		}
		d.Event, d.Location = linked, linked.Location
		details[url] = d
	}
	fields, err := shared.Document(details)
	if err != nil {
		return nil, 400
	}
	return fields, 200
}

func CreateFeedPost(ctx context.Context, db *mongo.Database, user bson.M, req dto.FeedCreate) (bson.M, int) {
	lat, lon, ok := feedPoint(user)
	if !ok || !feedUUID.MatchString(req.ID) {
		return nil, 400
	}
	posts := db.Collection(repository.Posts)
	filter := bson.M{"_id": req.ID}
	var post bson.M
	err := posts.FindOne(ctx, filter).Decode(&post)
	if err == mongo.ErrNoDocuments {
		details, code := feedDetails(ctx, db, user, req)
		if code != 200 {
			return nil, code
		}
		avatar := ""
		if images, _ := user["images"].(bson.A); len(images) > 0 {
			avatar, _ = images[0].(string)
		}
		post = bson.M{"_id": req.ID, "creatorUserId": user["userId"], "creatorName": user["name"], "creatorAvatarUrl": avatar, "createdAtIso": util.ISO(time.Now()), "imageUrls": req.ImageURLs, "imageDetails": details, "workspaceGroupId": user["workspaceGroupId"], "moderationStatus": "under-review", "locationGeo": bson.M{"type": "Point", "coordinates": bson.A{lon, lat}}}
		_, err = posts.InsertOne(ctx, post)
		if mongo.IsDuplicateKeyError(err) {
			post = nil
			err = posts.FindOne(ctx, filter).Decode(&post)
		}
	}
	if err != nil {
		return nil, 503
	}
	if post["creatorUserId"] != user["userId"] {
		return nil, 409
	}
	var first string
	switch urls := post["imageUrls"].(type) {
	case []string:
		if len(urls) > 0 {
			first = urls[0]
		}
	case bson.A:
		if len(urls) > 0 {
			first, _ = urls[0].(string)
		}
	}
	if first == "" {
		return nil, 503
	}
	details, _ := post["imageDetails"].(bson.M)
	detail, _ := details[first].(bson.M)
	caption, _ := detail["caption"].(string)
	scope, _ := post["workspaceGroupId"].(string)
	result, code := registerContent(ctx, db, "feed", req.ID, scope, user["userId"], caption, first, nil)
	if code != 200 {
		return nil, code
	}
	return mapper.FeedPost(post, result.item["status"], result.counts), 200
}

func RemoveFeedPost(ctx context.Context, db *mongo.Database, user bson.M, id string) (bson.M, int) {
	var post struct {
		Owner string `bson:"creatorUserId"`
		Scope string `bson:"workspaceGroupId"`
	}
	err := db.Collection(repository.Posts).FindOne(ctx, bson.M{"_id": id}, options.FindOne().SetProjection(bson.M{"creatorUserId": 1, "workspaceGroupId": 1})).Decode(&post)
	if err == mongo.ErrNoDocuments {
		return nil, 404
	}
	if err != nil {
		return nil, 503
	}
	if post.Owner != user["userId"] {
		return nil, 403
	}
	return removeFeed(ctx, db, id, post.Owner, post.Scope)
}

func SaveFeedSeen(ctx context.Context, db *mongo.Database, user bson.M, ids []string, limit int) ([]string, int) {
	if len(ids) == 0 || len(ids) > limit {
		return nil, 400
	}
	known := make(map[string]bool, len(ids))
	unique := make([]string, 0, len(ids))
	for _, id := range ids {
		if !feedUUID.MatchString(id) {
			return nil, 400
		}
		if !known[id] {
			unique = append(unique, id)
			known[id] = true
		}
	}
	if repository.MarkSeen(ctx, db, user, unique) != nil {
		return nil, 503
	}
	return unique, 200
}

func parseFeedCursor(raw string) (*dto.FeedCursor, bool) {
	if strings.TrimSpace(raw) == "" {
		return nil, true
	}
	bucket, rest, ok := strings.Cut(raw, "|")
	if !ok {
		return nil, false
	}
	created, id, ok := strings.Cut(rest, "|")
	n, err := strconv.Atoi(bucket)
	if !ok || err != nil || n < 0 || n > 5000 || !feedUUID.MatchString(id) || util.ParseExactInstant(created) == nil {
		return nil, false
	}
	return &dto.FeedCursor{Bucket: n, CreatedAtISO: created, ID: id}, true
}

func FeedPage(ctx context.Context, db *mongo.Database, user bson.M, q dto.FeedSync, sync bool) (dto.FeedPage, int) {
	var page dto.FeedPage
	switch q.Status {
	case "public", "seen", "accepted", "under-review", "rejected", "blocked":
	default:
		return page, 400
	}
	lat, lon, valid := feedPoint(user)
	cursor, ok := parseFeedCursor(q.Cursor)
	if !valid || !ok || sync && q.Status != "public" {
		return page, 400
	}
	if sync {
		if _, code := SaveFeedSeen(ctx, db, user, q.SeenPostIDs, 5000); code != 200 {
			return page, code
		}
	}
	limit := max(1, min(50, int(q.PageSize)))
	posts, err := repository.FeedPage(ctx, db, user, q.Status, lat, lon, cursor, limit+1)
	if err != nil {
		return page, 503
	}
	if len(posts) > limit {
		posts = posts[:limit]
		last := posts[limit-1]
		next := strconv.Itoa(int(feedCoordinate(last["distanceBucket"]))) + "|" + last["createdAtIso"].(string) + "|" + last["_id"].(string)
		page.NextCursor = &next
	}
	page.Items = make([]bson.M, len(posts))
	for i, post := range posts {
		page.Items[i] = mapper.FeedPost(post, post["moderationStatus"], nil)
	}
	page.Context, _ = user["feedCounters"].(bson.M)
	if page.Context == nil {
		page.Context = bson.M{"revision": int64(0), "counts": bson.M{}}
	} else {
		page.Context = bson.M{"revision": page.Context["revision"], "counts": page.Context["counts"]}
	}
	if q.Status == "public" || q.Status == "seen" {
		page.Total, err = repository.CountFeed(ctx, db, user, q.Status)
		if err != nil {
			return page, 503
		}
	} else {
		counts, _ := page.Context["counts"].(bson.M)
		page.Total = int64(accounts.Count(counts[q.Status]))
	}
	return page, 200
}

func FeedEvents(ctx context.Context, db *mongo.Database, user bson.M, size int32, cursor string) (dto.FeedEventPage, int) {
	var page dto.FeedEventPage
	opts, err := events.FeedEventOptions(ctx, db, user, nil)
	if err != nil {
		return page, 503
	}
	start := 0
	if strings.TrimSpace(cursor) != "" {
		for i, option := range opts {
			if option.Event.ID == cursor {
				start = i + 1
				break
			}
		}
		if start == 0 {
			return page, 400
		}
	}
	end := min(len(opts), start+max(1, min(50, int(size))))
	page.Items, page.Total = opts[start:end], len(opts)
	if end < len(opts) {
		page.NextCursor = &opts[end-1].Event.ID
	}
	return page, 200
}
