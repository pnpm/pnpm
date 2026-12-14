//! Glob matching and ordered include/ignore pattern lists.
//!
//! The pattern syntax is intentionally tiny: `*` matches any sequence of
//! characters (including empty), `?` matches one character, and every other
//! character is matched literally. Pattern lists also interpret a leading `!`
//! as an ignore rule; [`WildcardMatcher`] treats it literally.
//!
//! A pattern without `?` is matched by [`pnpm_star_glob::StarGlob`], whose
//! match Creusot proves. A pattern with `?` compiles to an anchored regular
//! expression.

use std::sync::Arc;

use pnpm_star_glob::StarGlob;
use regex::Regex;

/// Compile a list of patterns into a matcher returning the index of the
/// first matching include, or `None` when nothing matches.
///
/// The match position is an `Option<usize>` rather than an `i32` /
/// `-1`-sentinel, the same information, idiomatic for Rust.
#[must_use]
pub fn create_matcher_with_index(patterns: &[String]) -> MatcherWithIndex {
    match patterns.len() {
        0 => MatcherWithIndex(MatcherImpl::Never),
        1 => MatcherWithIndex(MatcherImpl::Single(compile_single(&patterns[0]))),
        _ => MatcherWithIndex(compile_many(patterns)),
    }
}

/// Compile a list of patterns into a matcher returning `true` whenever
/// any include matches and no ignore overrides it.
#[must_use]
pub fn create_matcher(patterns: &[String]) -> Matcher {
    Matcher(create_matcher_with_index(patterns))
}

/// Returns `true` when at least one pattern in `patterns` is an include rule
/// (does not start with `'!'`).
#[must_use]
pub fn has_include_pattern(patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pattern| !pattern.starts_with('!'))
}

/// Drops ignore-only rules from `filtered` when `original` included at least
/// one positive pattern, preventing a domain projection from turning leftover
/// `'!'` exclusions into a match-everything-except-exclusions list.
#[must_use]
pub fn prune_orphan_ignores(mut filtered: Vec<String>, original: &[String]) -> Vec<String> {
    if has_include_pattern(original) && !has_include_pattern(&filtered) {
        filtered.clear();
    }
    filtered
}

/// Boolean matcher, opaque wrapper around [`MatcherWithIndex`].
#[derive(Clone)]
pub struct Matcher(MatcherWithIndex);

impl Matcher {
    /// Returns `true` when `input` matches at least one include and no
    /// ignore rule overrides it. Empty pattern lists never match.
    #[must_use]
    pub fn matches(&self, input: &str) -> bool {
        self.0.matches(input).is_some()
    }

    /// Evaluates the ordered include and ignore rules across all `inputs`
    /// representing one item (such as a package name and its manifest aliases).
    #[must_use]
    pub fn matches_any(&self, inputs: &[&str]) -> bool {
        !inputs.is_empty() && self.0.0.matches_any(inputs)
    }

    /// `true` iff this matcher is statically guaranteed to never
    /// match any input, i.e. compiled from an empty pattern list.
    /// Lets callers short-circuit before they walk a graph and call
    /// [`Self::matches`] for every alias.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(self.0.0, MatcherImpl::Never)
    }

    /// Matches what `self` matches and `ignored` does not. Each matcher keeps
    /// its own ordered rules, so a `!` exception in `ignored` re-admits an
    /// input instead of excluding it.
    #[must_use]
    pub fn except(self, ignored: Matcher) -> Matcher {
        match (self.0.0, ignored.0.0) {
            (selected, MatcherImpl::Never) => Matcher(MatcherWithIndex(selected)),
            (MatcherImpl::Never, _) => Matcher(MatcherWithIndex(MatcherImpl::Never)),
            (selected, ignored) => {
                Matcher(MatcherWithIndex(MatcherImpl::Except(Arc::new((selected, ignored)))))
            }
        }
    }
}

/// Matcher returning the *index* of the include that matched.
#[derive(Clone)]
pub struct MatcherWithIndex(MatcherImpl);

impl MatcherWithIndex {
    #[must_use]
    pub fn matches(&self, input: &str) -> Option<usize> {
        self.0.matches(input)
    }
}

#[derive(Clone)]
enum MatcherImpl {
    /// Empty pattern list.
    Never,
    /// Single-pattern fast path.
    Single(SingleMatcher),
    /// Many-pattern path with no ignore rules.
    AllInclude(Arc<[CompiledPattern]>),
    /// Many-pattern path with no include rules.
    AllIgnore(Arc<[CompiledPattern]>),
    /// Mixed includes and ignores.
    Mixed(Arc<[CompiledPattern]>),
    /// [`Matcher::except`]: the first matcher, less what the second matches.
    Except(Arc<(MatcherImpl, MatcherImpl)>),
}

impl MatcherImpl {
    fn matches(&self, input: &str) -> Option<usize> {
        match self {
            MatcherImpl::Never => None,
            MatcherImpl::Single(single) => single.matches(input),
            MatcherImpl::AllInclude(patterns) => first_include(patterns, input),
            MatcherImpl::AllIgnore(patterns) => none_ignores(patterns, input),
            MatcherImpl::Mixed(patterns) => last_verdict(patterns, input),
            MatcherImpl::Except(pair) => {
                let (selected, ignored) = &**pair;
                selected
                    .matches(input)
                    .filter(|_| ignored.matches(input).is_none())
            }
        }
    }

    fn matches_any(&self, inputs: &[&str]) -> bool {
        match self {
            MatcherImpl::Never => false,
            MatcherImpl::Single(single) => single.matches_any(inputs),
            MatcherImpl::AllInclude(patterns) => inputs
                .iter()
                .any(|input| first_include(patterns, input).is_some()),
            MatcherImpl::AllIgnore(patterns) => !inputs
                .iter()
                .any(|input| none_ignores(patterns, input).is_none()),
            MatcherImpl::Mixed(patterns) => mixed_verdict_any(patterns, inputs),
            MatcherImpl::Except(pair) => {
                let (selected, ignored) = &**pair;
                selected.matches_any(inputs) && !ignored.matches_any(inputs)
            }
        }
    }
}

fn mixed_verdict_any(patterns: &[CompiledPattern], inputs: &[&str]) -> bool {
    let mut included = false;
    for pattern in patterns {
        if inputs
            .iter()
            .any(|input| pattern.matches(input))
        {
            included = !pattern.is_ignore;
        }
    }
    included
}

/// The first include pattern that matches, by position.
fn first_include(patterns: &[CompiledPattern], input: &str) -> Option<usize> {
    patterns
        .iter()
        .position(|pattern| {
            debug_assert!(!pattern.is_ignore);
            pattern.matches(input)
        })
}

/// Position `0` unless an ignore pattern matches: with no include rules,
/// everything the ignores leave alone is included.
fn none_ignores(patterns: &[CompiledPattern], input: &str) -> Option<usize> {
    let ignored = patterns
        .iter()
        .any(|pattern| {
            debug_assert!(pattern.is_ignore);
            pattern.matches(input)
        });
    (!ignored).then_some(0)
}

/// Includes and ignores in one list: a later ignore cancels an earlier
/// include, and only the first include after it counts again.
fn last_verdict(patterns: &[CompiledPattern], input: &str) -> Option<usize> {
    let mut sticky: Option<usize> = None;
    for (index, pattern) in patterns.iter().enumerate() {
        if !pattern.matches(input) {
            continue;
        }
        if pattern.is_ignore {
            sticky = None;
        } else if sticky.is_none() {
            sticky = Some(index);
        }
    }
    sticky
}

#[derive(Clone)]
struct SingleMatcher {
    glob: WildcardMatcher,
    is_ignore: bool,
}

impl SingleMatcher {
    fn matches(&self, input: &str) -> Option<usize> {
        let raw = self.glob.matches(input);
        let matched = if self.is_ignore { !raw } else { raw };
        matched.then_some(0)
    }

    fn matches_any(&self, inputs: &[&str]) -> bool {
        let any_hit = inputs
            .iter()
            .any(|input| self.glob.matches(input));
        if self.is_ignore { !any_hit } else { any_hit }
    }
}

#[derive(Clone)]
struct CompiledPattern {
    glob: WildcardMatcher,
    is_ignore: bool,
}

impl CompiledPattern {
    fn matches(&self, input: &str) -> bool {
        self.glob.matches(input)
    }
}

fn compile_single(pattern: &str) -> SingleMatcher {
    if let Some(rest) = pattern.strip_prefix('!') {
        SingleMatcher { glob: WildcardMatcher::new(rest), is_ignore: true }
    } else {
        SingleMatcher { glob: WildcardMatcher::new(pattern), is_ignore: false }
    }
}

fn compile_many(patterns: &[String]) -> MatcherImpl {
    let mut compiled: Vec<CompiledPattern> = Vec::with_capacity(patterns.len());
    let mut has_include = false;
    let mut has_ignore = false;
    for pattern in patterns {
        if let Some(rest) = pattern.strip_prefix('!') {
            has_ignore = true;
            compiled.push(CompiledPattern { glob: WildcardMatcher::new(rest), is_ignore: true });
        } else {
            has_include = true;
            compiled.push(CompiledPattern {
                glob: WildcardMatcher::new(pattern),
                is_ignore: false,
            });
        }
    }
    let arc: Arc<[CompiledPattern]> = compiled.into();
    match (has_include, has_ignore) {
        (true, false) => MatcherImpl::AllInclude(arc),
        (false, true) => MatcherImpl::AllIgnore(arc),
        // The two-pattern paths above always set at least one of the
        // booleans; this arm is only reached when both are true (the
        // mixed case) or when `patterns` is empty (handled by the
        // caller). Treat unreachable-by-construction cases as Mixed
        // for safety.
        _ => MatcherImpl::Mixed(arc),
    }
}

/// A compiled glob pattern. `*` matches any sequence including empty,
/// `?` matches one character, and every other character is literal. The
/// match is anchored: the pattern must consume the whole input.
#[derive(Clone)]
pub struct WildcardMatcher(Glob);

#[derive(Clone)]
enum Glob {
    Star(Arc<StarGlob>),
    Question(Regex),
}

impl WildcardMatcher {
    /// Compiles a pattern. A leading `!` is literal, not an ignore rule.
    ///
    /// # Panics
    ///
    /// Panics if a pattern containing `?` compiles to a regular expression
    /// larger than the `regex` crate's size limit.
    #[must_use]
    pub fn new(pattern: &str) -> Self {
        if !pattern.contains('?') {
            return WildcardMatcher(Glob::Star(Arc::new(StarGlob::new(pattern))));
        }
        let mut regex_pattern = String::from(r"\A");
        for character in pattern.chars() {
            match character {
                '*' => regex_pattern.push_str("(?s:.*)"),
                '?' => regex_pattern.push_str("(?s:.)"),
                literal => regex_pattern.push_str(&regex::escape(&literal.to_string())),
            }
        }
        regex_pattern.push_str(r"\z");
        let compiled = Regex::new(&regex_pattern)
            .expect("escaped wildcard patterns are valid regular expressions");
        WildcardMatcher(Glob::Question(compiled))
    }

    /// Returns whether the pattern consumes the whole input.
    #[must_use]
    pub fn matches(&self, input: &str) -> bool {
        match &self.0 {
            Glob::Star(glob) => glob.matches(input),
            Glob::Question(pattern) => pattern.is_match(input),
        }
    }
}

#[cfg(test)]
mod tests;
