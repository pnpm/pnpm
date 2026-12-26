use super::{
    PackageMetaCache,
    PackumentSource,
    PickPackageContext,
    PickPackageError,
    PickPackageOptions,
    PickPackageResult,
    cache_hit::handle_cache_hit,
    state::PickState,
};
use crate::{
    mirror::MirrorProbe,
    pick_package_from_meta::RegistryPackageSpec,
};

type OfflinePick = Result<Option<PickPackageResult>, PickPackageError>;

fn needs_another_copy(result: &OfflinePick) -> bool {
    match result {
        Ok(Some(result)) => result.picked_package.is_none(),
        Ok(None)
        | Err(
            PickPackageError::NoOfflineMeta { .. }
            | PickPackageError::Pick(crate::PickPackageFromMetaError::MissingTime { .. }),
        ) => true,
        Err(_) => false,
    }
}

fn prefer_match(primary: OfflinePick, next: OfflinePick) -> OfflinePick {
    match next {
        Ok(None) | Err(PickPackageError::NoOfflineMeta { .. }) => primary,
        Ok(Some(result)) if result.picked_package.is_none() && !matches!(primary, Ok(None)) => {
            primary
        }
        result => result,
    }
}

impl PickState<'_> {
    /// Another install can update the disk mirror after this process cached it.
    pub(super) async fn retry_offline_disk(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        memory: OfflinePick,
        source: Option<PackumentSource>,
        probe: &mut MirrorProbe,
    ) -> OfflinePick {
        if opts.policy.published_by.is_none() || !needs_another_copy(&memory) {
            return memory;
        }
        if let Some(PackumentSource::Mirror { written_at: Some(time) }) = source
            && self.mirror_mtime(probe) == Some(time)
        {
            return memory;
        }
        let Some(meta) = self.mirror_meta(&mut None, probe).await else {
            return memory;
        };
        prefer_match(memory, self.offline_pick(ctx, spec, opts, meta, probe).await.map(Some))
    }

    pub(super) async fn with_offline_age_fallback(
        &self,
        ctx: &PickPackageContext<'_, impl PackageMetaCache>,
        spec: &RegistryPackageSpec,
        opts: &PickPackageOptions<'_>,
        primary: OfflinePick,
    ) -> OfflinePick {
        if !needs_another_copy(&primary) {
            return primary;
        }
        let Some(other) = self.alternate_age_mirror(ctx, spec, opts) else {
            return primary;
        };
        let mut probe = MirrorProbe::Unprobed;
        let (memory, source) = if other.cache_use.memory
            && let Some(entry) = ctx.metadata.meta_cache.get(&other.cache_key)
        {
            let source = entry.source;
            (handle_cache_hit(ctx, &other, spec, opts, entry, &mut probe).await, Some(source))
        } else {
            (Ok(None), None)
        };
        let alternate = other.retry_offline_disk(ctx, spec, opts, memory, source, &mut probe).await;
        prefer_match(primary, alternate)
    }
}
