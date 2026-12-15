use super::{
    Included,
    default_rules::DirDefaults,
    rule::{
        IgnoreRule,
        MatchScratch,
        PathSuffix,
    },
};

#[derive(Clone, Copy)]
pub(super) enum CheckScope {
    FileOnly,
    Both,
    DirOnly,
}

#[derive(Default)]
pub(super) struct CompiledRules {
    pub(super) rules: Vec<IgnoreRule>,
    pub(super) last_negation_end: usize,
    pub(super) last_exclusion_end: usize,
    pub(super) has_exclusions: bool,
}

impl CompiledRules {
    pub(super) fn new(rules: Vec<IgnoreRule>) -> Self {
        let last_negation_end = rules
            .iter()
            .rposition(|rule| rule.negate)
            .map_or(0, |index| index + 1);
        let last_exclusion_end = rules
            .iter()
            .rposition(|rule| !rule.negate)
            .map_or(0, |index| index + 1);
        let has_exclusions = last_exclusion_end > 0;
        Self { rules, last_negation_end, last_exclusion_end, has_exclusions }
    }
}

/// The rules of one directory on the walk, linked to its ancestors'.
pub(super) struct DirRules<'a> {
    /// Only explicitly named files may be kept below an excluded directory.
    pub(super) named_only: bool,
    pub(super) parent: Option<&'a DirRules<'a>>,
    /// Depth of this directory below the package root (root is `0`).
    pub(super) depth: usize,
    /// Evaluated before `rules`.
    pub(super) defaults: DirDefaults,
    pub(super) rules: CompiledRules,
    /// Whether the parent includes the directory itself, not only paths
    /// below it. Only then may the directory's own rules re-include an entry
    /// its ancestors exclude.
    pub(super) exact: bool,
    /// Whether this directory or an ancestor has an exclusion rule.
    pub(super) has_exclusions: bool,
}

impl DirRules<'_> {
    /// ignore-walk's `filterEntry` over pre-split package-relative `segs`.
    /// `may_match_defaults` is whether `segs` has a segment the default rules
    /// may match; without one, only user rules apply.
    pub(super) fn includes(
        &self,
        segs: &[&str],
        suffix: PathSuffix,
        scope: CheckScope,
        may_match_defaults: bool,
        scratch: &mut MatchScratch,
    ) -> Included {
        if !self.has_exclusions && !may_match_defaults {
            return Included { as_file: true, as_dir: true };
        }
        let (mut inc, active_scope) = match self.parent {
            None => (Included { as_file: true, as_dir: true }, Some(scope)),
            Some(parent) => {
                let parent_inc = parent.includes(segs, suffix, scope, may_match_defaults, scratch);
                let next_scope =
                    if self.exact { Some(scope) } else { narrow_scope(scope, parent_inc) };
                (parent_inc, next_scope)
            }
        };
        let Some(active_scope) = active_scope else {
            return inc;
        };
        let entry_segs = &segs[self.depth..];
        let entry_basename = (self.depth + 1 < segs.len()).then(|| segs[segs.len() - 1]);
        let context = RuleMatchContext { entry_segs, suffix, entry_basename };
        let defaults = self.defaults.rules(may_match_defaults);
        if !defaults.is_empty() {
            let default_slice = RuleSlice {
                rules: defaults,
                last_negation_end: 0,
                last_exclusion_end: defaults.len(),
            };
            inc = apply_rule_slice(default_slice, inc, active_scope, context, scratch);
        }
        let own_slice = RuleSlice {
            rules: &self.rules.rules,
            last_negation_end: self.rules.last_negation_end,
            last_exclusion_end: self.rules.last_exclusion_end,
        };
        apply_rule_slice(own_slice, inc, active_scope, context, scratch)
    }
}

#[derive(Clone, Copy)]
struct RuleSlice<'a> {
    rules: &'a [IgnoreRule],
    last_negation_end: usize,
    last_exclusion_end: usize,
}

#[derive(Clone, Copy)]
struct RuleMatchContext<'a> {
    entry_segs: &'a [&'a str],
    suffix: PathSuffix,
    entry_basename: Option<&'a str>,
}

fn narrow_scope(scope: CheckScope, parent: Included) -> Option<CheckScope> {
    match (scope, parent.as_file, parent.as_dir) {
        (CheckScope::FileOnly, true, _) | (CheckScope::Both, true, false) => {
            Some(CheckScope::FileOnly)
        }
        (CheckScope::DirOnly, _, true) | (CheckScope::Both, false, true) => {
            Some(CheckScope::DirOnly)
        }
        (CheckScope::Both, true, true) => Some(CheckScope::Both),
        (CheckScope::FileOnly, false, _)
        | (CheckScope::DirOnly, _, false)
        | (CheckScope::Both, false, false) => None,
    }
}

fn can_stop_slice(slice: RuleSlice<'_>, index: usize, scope: CheckScope, inc: Included) -> bool {
    let excluded_done = match scope {
        CheckScope::FileOnly => !inc.as_file,
        CheckScope::DirOnly => !inc.as_dir,
        CheckScope::Both => !inc.as_file && !inc.as_dir,
    };
    if excluded_done && index >= slice.last_negation_end {
        return true;
    }
    let included_done = match scope {
        CheckScope::FileOnly => inc.as_file,
        CheckScope::DirOnly => inc.as_dir,
        CheckScope::Both => inc.as_file && inc.as_dir,
    };
    included_done && index >= slice.last_exclusion_end
}

/// Folds `slice` over `inc` for the requested targets (`scope`), stopping early
/// once no remaining rule can flip any active target.
fn apply_rule_slice(
    slice: RuleSlice<'_>,
    mut inc: Included,
    scope: CheckScope,
    context: RuleMatchContext<'_>,
    scratch: &mut MatchScratch,
) -> Included {
    for (index, rule) in slice.rules.iter().enumerate() {
        if can_stop_slice(slice, index, scope, inc) {
            break;
        }
        inc = apply_one_rule(rule, inc, scope, context, scratch);
    }
    inc
}

fn apply_one_rule(
    rule: &IgnoreRule,
    mut inc: Included,
    scope: CheckScope,
    context: RuleMatchContext<'_>,
    scratch: &mut MatchScratch,
) -> Included {
    let Some(active) = active_targets(scope, inc, rule.negate) else {
        return inc;
    };
    if rule.matches_segments_base(context.entry_segs, context.suffix, scratch) {
        match active {
            CheckScope::FileOnly => inc.as_file = rule.negate,
            CheckScope::DirOnly => inc.as_dir = rule.negate,
            CheckScope::Both => {
                inc.as_file = rule.negate;
                inc.as_dir = rule.negate;
            }
        }
        return inc;
    }
    if matches!(active, CheckScope::DirOnly | CheckScope::Both)
        && matches_as_dir(rule, context, scratch)
    {
        inc.as_dir = rule.negate;
    }
    inc
}

fn active_targets(scope: CheckScope, inc: Included, negate: bool) -> Option<CheckScope> {
    let check_file =
        matches!(scope, CheckScope::FileOnly | CheckScope::Both) && negate != inc.as_file;
    let check_dir = matches!(scope, CheckScope::DirOnly | CheckScope::Both) && negate != inc.as_dir;
    match (check_file, check_dir) {
        (false, false) => None,
        (true, false) => Some(CheckScope::FileOnly),
        (false, true) => Some(CheckScope::DirOnly),
        (true, true) => Some(CheckScope::Both),
    }
}

fn matches_as_dir(
    rule: &IgnoreRule,
    context: RuleMatchContext<'_>,
    scratch: &mut MatchScratch,
) -> bool {
    rule.matches_segments_as_dir(context.entry_segs, scratch)
        || context.entry_basename.is_some_and(|base| {
            rule.is_relative() && rule.matches_segments_as_dir(&[base], scratch)
        })
}
