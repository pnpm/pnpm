//! The caret, tilde, X-range, and `*` desugaring JS `semver` applies to
//! each whitespace-separated comparator of a range.

use super::{
    ANY_VERSION_RANGE,
    NULL_SET_COMPARATOR,
    partial::{
        Component,
        inc_num,
        invalid_xrange_order,
        parse_xrange_plain,
        strip_gtlt_operator,
    },
};

pub(super) fn expand_comparator(comp: &str, lower_floor: &str) -> Option<String> {
    let caret = replace_caret(comp, lower_floor)?;
    let tilde = caret
        .split(' ')
        .map(|comp| replace_tilde(comp, lower_floor))
        .collect::<Option<Vec<_>>>()?
        .join(" ");
    let xrange = tilde
        .split(' ')
        .map(|comp| replace_xrange(comp, lower_floor))
        .collect::<Option<Vec<_>>>()?
        .join(" ");
    Some(replace_first_star(xrange.trim_matches(' ')))
}

fn replace_caret(comp: &str, lower_floor: &str) -> Option<String> {
    let Some(rest) = comp.strip_prefix('^') else {
        return Some(comp.to_string());
    };
    let Some(ver) = parse_xrange_plain(rest) else {
        return Some(comp.to_string());
    };
    match (ver.major, ver.minor, ver.patch, ver.pre) {
        (Component::Wildcard, _, _, _) => Some(String::new()),
        (Component::Digits(maj), None | Some(Component::Wildcard), _, _) => {
            Some(format!(">={maj}.0.0{lower_floor} <{}.0.0-0", inc_num(maj)?))
        }
        (
            Component::Digits(maj),
            Some(Component::Digits(min)),
            None | Some(Component::Wildcard),
            _,
        ) => Some(caret_partial_patch(maj, min, lower_floor)?),
        (
            Component::Digits(maj),
            Some(Component::Digits(min)),
            Some(Component::Digits(pat)),
            pre,
        ) => Some(caret_full(maj, min, pat, pre)?),
    }
}

fn caret_partial_patch(maj: &str, min: &str, lower_floor: &str) -> Option<String> {
    if maj == "0" {
        Some(format!(">={maj}.{min}.0{lower_floor} <{maj}.{}.0-0", inc_num(min)?))
    } else {
        Some(format!(">={maj}.{min}.0{lower_floor} <{}.0.0-0", inc_num(maj)?))
    }
}

fn caret_full(maj: &str, min: &str, pat: &str, pre: Option<&str>) -> Option<String> {
    let lower = match pre {
        Some(pre) => format!(">={maj}.{min}.{pat}-{pre}"),
        None => format!(">={maj}.{min}.{pat}"),
    };
    let upper = if maj == "0" && min == "0" {
        format!("<{maj}.{min}.{}-0", inc_num(pat)?)
    } else if maj == "0" {
        format!("<{maj}.{}.0-0", inc_num(min)?)
    } else {
        format!("<{}.0.0-0", inc_num(maj)?)
    };
    Some(format!("{lower} {upper}"))
}

fn replace_tilde(comp: &str, lower_floor: &str) -> Option<String> {
    let Some(rest) = comp
        .strip_prefix("~>")
        .or_else(|| comp.strip_prefix('~'))
    else {
        return Some(comp.to_string());
    };
    let Some(ver) = parse_xrange_plain(rest) else {
        return Some(comp.to_string());
    };
    match (ver.major, ver.minor, ver.patch, ver.pre) {
        (Component::Wildcard, _, _, _) => Some(String::new()),
        (Component::Digits(maj), None | Some(Component::Wildcard), _, _) => {
            Some(format!(">={maj}.0.0{lower_floor} <{}.0.0-0", inc_num(maj)?))
        }
        (
            Component::Digits(maj),
            Some(Component::Digits(min)),
            None | Some(Component::Wildcard),
            _,
        ) => Some(format!(">={maj}.{min}.0{lower_floor} <{maj}.{}.0-0", inc_num(min)?)),
        (
            Component::Digits(maj),
            Some(Component::Digits(min)),
            Some(Component::Digits(pat)),
            Some(pre),
        ) => Some(format!(">={maj}.{min}.{pat}-{pre} <{maj}.{}.0-0", inc_num(min)?)),
        (
            Component::Digits(maj),
            Some(Component::Digits(min)),
            Some(Component::Digits(pat)),
            None,
        ) => Some(format!(">={maj}.{min}.{pat} <{maj}.{}.0-0", inc_num(min)?)),
    }
}

fn replace_xrange(comp: &str, lower_floor: &str) -> Option<String> {
    let trimmed = comp.trim_matches(' ');
    let (gtlt, after_op) = strip_gtlt_operator(trimmed);
    let Some(ver) = parse_xrange_plain(after_op) else {
        return Some(trimmed.to_string());
    };
    if invalid_xrange_order(&ver) {
        return Some(trimmed.to_string());
    }
    let is_wild = |part: Option<Component<'_>>| !matches!(part, Some(Component::Digits(_)));
    if !is_wild(Some(ver.major)) && !is_wild(ver.minor) && !is_wild(ver.patch) {
        return Some(trimmed.to_string());
    }
    let op = if gtlt == "=" { "" } else { gtlt };
    let Component::Digits(maj) = ver.major else {
        return Some(if matches!(op, ">" | "<") {
            NULL_SET_COMPARATOR.to_string()
        } else {
            ANY_VERSION_RANGE.to_string()
        });
    };
    format_numeric_xrange(op, maj, ver.minor, lower_floor)
}

fn format_numeric_xrange(
    op: &str,
    maj: &str,
    minor: Option<Component<'_>>,
    lower_floor: &str,
) -> Option<String> {
    match (op, minor) {
        ("", None | Some(Component::Wildcard)) => {
            Some(format!(">={maj}.0.0{lower_floor} <{}.0.0-0", inc_num(maj)?))
        }
        ("", Some(Component::Digits(min))) => {
            Some(format!(">={maj}.{min}.0{lower_floor} <{maj}.{}.0-0", inc_num(min)?))
        }
        (">", None | Some(Component::Wildcard)) => {
            Some(format!(">={}.0.0{lower_floor}", inc_num(maj)?))
        }
        (">", Some(Component::Digits(min))) => {
            Some(format!(">={maj}.{}.0{lower_floor}", inc_num(min)?))
        }
        ("<=", None | Some(Component::Wildcard)) => Some(format!("<{}.0.0-0", inc_num(maj)?)),
        ("<=", Some(Component::Digits(min))) => Some(format!("<{maj}.{}.0-0", inc_num(min)?)),
        ("<", None | Some(Component::Wildcard)) => Some(format!("<{maj}.0.0-0")),
        ("<", Some(Component::Digits(min))) => Some(format!("<{maj}.{min}.0-0")),
        (_, None | Some(Component::Wildcard)) => Some(format!(">={maj}.0.0{lower_floor}")),
        (_, Some(Component::Digits(min))) => Some(format!(">={maj}.{min}.0{lower_floor}")),
    }
}

fn replace_first_star(comp: &str) -> String {
    let Some(star_idx) = comp.find('*') else {
        return comp.to_string();
    };
    let bytes = comp.as_bytes();
    let mut start = star_idx;
    if start > 0 && bytes[start - 1] == b' ' {
        start -= 1;
    }
    if start > 0 && bytes[start - 1] == b'=' {
        start -= 1;
    }
    if start > 0 && matches!(bytes[start - 1], b'<' | b'>') {
        start -= 1;
    }
    format!("{}{}", &comp[..start], &comp[star_idx + 1..])
}
