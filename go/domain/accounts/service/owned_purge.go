package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/transport"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/transport"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/transport"
)

func purgeScope(p *accounts.PurgeContext) transport.JobScope {
	active := true
	return transport.JobScope{Active: &active, GroupID: p.Group}
}

func (owner ProductPurge) purgeOwned(ctx context.Context, p *accounts.PurgeContext) error {
	scope := purgeScope(p)
	eventOwner := owner.clients[events.Privacy].For(p.Storage.Demo)
	var items events.Targets
	if err := eventOwner.Post(ctx, events.FindOwned, "find-owned-events-for-purge", 2<<20, 8<<20, transport.UserCommand{Scope: scope, UserID: p.Job.UserID}, &items); err != nil {
		return err
	}
	if items.Targets == nil {
		return transport.ErrInvalid
	}
	ids, sources := []string{}, []string{}
	for _, row := range items.Targets {
		ids = append(ids, string(row.ID))
		if row.SourceID != "" {
			sources = append(sources, row.SourceID)
		}
	}
	if !transport.ValidPurgeIDs(ids) || !transport.ValidPurgeIDs(sources) {
		return transport.ErrInvalid
	}
	if err := p.RememberOwned(ctx, sources, nil); err != nil {
		return err
	}
	if len(ids)+len(p.Job.OwnedEventIDs) > 0 {
		if err := eventOwner.Purge(ctx, events.DeleteOwned, events.Owned{Scope: scope, Documents: ids, Sources: append([]string{}, p.Job.OwnedEventIDs...)}); err != nil {
			return err
		}
	}
	if err := p.Mark(ctx, "owned-assets"); err != nil {
		return err
	}
	assetOwner := owner.clients[assets.Privacy].For(p.Storage.Demo)
	var rows []assets.AssetID
	if err := owner.clients[assets.Ownership].For(p.Storage.Demo).Post(ctx, assets.ByOwner, "by-owner", 2<<20, 8<<20, assets.OwnerQuery{ID: p.Job.UserID}, &rows); err != nil {
		return err
	}
	if rows == nil {
		return transport.ErrInvalid
	}
	discovered := make([]string, 0, len(rows))
	for _, row := range rows {
		discovered = append(discovered, row.ID)
	}
	if !transport.ValidPurgeIDs(discovered) {
		return transport.ErrInvalid
	}
	if err := p.RememberOwned(ctx, nil, discovered); err != nil {
		return err
	}
	command := transport.PurgeIDs{Scope: scope, IDs: discovered}
	if len(discovered) > 0 {
		if err := assetOwner.Purge(ctx, assets.Media, command); err != nil {
			return err
		}
	}
	if len(p.Job.OwnedAssetIDs) > 0 {
		if err := eventOwner.Purge(ctx, events.AssetMembers, transport.PurgeIDs{Scope: scope, IDs: p.Job.OwnedAssetIDs}); err != nil {
			return err
		}
	}
	if len(discovered) > 0 {
		return assetOwner.Purge(ctx, assets.Records, command)
	}
	return nil
}

func (owner ProductPurge) purgeResources(ctx context.Context, p *accounts.PurgeContext) error {
	return owner.clients[events.Privacy].For(p.Storage.Demo).Purge(ctx, events.Resources, events.ResourceCommand{UserCommand: transport.UserCommand{Scope: purgeScope(p), UserID: p.Job.UserID}, EventIDs: append([]string{}, p.Job.OwnedEventIDs...), AssetIDs: append([]string{}, p.Job.OwnedAssetIDs...)})
}
