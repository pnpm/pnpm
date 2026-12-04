//! What each shell reads from the text the crate root writes.

use creusot_std::{
    logic::Seq,
    macros::{
        logic,
        variant,
    },
};

/// `head` and then the text `rest` holds, or `None` where `rest` is `None`.
#[logic(open, inline)]
pub fn prepended(head: char, rest: Option<Seq<char>>) -> Option<Seq<char>> {
    pearlite! {
        match rest {
            Some(rest) => Some(Seq::singleton(head).concat(rest)),
            None => None,
        }
    }
}

/// What `sh` reads from `word`, a run of single-quoted strings and `\'`:
/// inside quotes every character but `'` is itself, and `'` ends them;
/// outside quotes `'` opens them and `\'` is `'`. `quoted` says whether the
/// word starts inside quotes. `None` for an unterminated quote and for any
/// other character outside quotes, which this reading does not cover.
#[logic(open)]
#[variant(word.len())]
pub fn sh_read(word: Seq<char>, quoted: bool) -> Option<Seq<char>> {
    pearlite! {
        if word.len() == 0 && quoted {
            None
        } else if word.len() == 0 {
            Some(Seq::empty())
        } else if word[0] == '\'' {
            sh_read(word.tail(), !quoted)
        } else if quoted {
            prepended(word[0], sh_read(word.tail(), true))
        } else if starts_with_escaped_quote(word) {
            prepended('\'', sh_read(word.tail().tail(), false))
        } else {
            None
        }
    }
}

/// `word` starts with `\'`, which `sh` reads as `'` outside quotes.
#[logic(open, inline)]
pub fn starts_with_escaped_quote(word: Seq<char>) -> bool {
    pearlite! { word.len() >= 2 && word[0] == '\\' && word[1] == '\'' }
}

/// How [`crate::sh_single_quote`] writes `character` inside its quotes.
#[logic(open)]
pub fn sh_escape(character: char) -> Seq<char> {
    pearlite! {
        if character == '\'' {
            Seq::singleton('\'')
                .concat(Seq::singleton('\\'))
                .concat(Seq::singleton('\''))
                .concat(Seq::singleton('\''))
        } else {
            Seq::singleton(character)
        }
    }
}

/// How [`crate::sh_single_quote`] writes `text` inside its quotes.
#[logic(open)]
pub fn sh_escaped(text: Seq<char>) -> Seq<char> {
    pearlite! { text.flat_map(|character: char| sh_escape(character)) }
}

/// What `cmd` reads from `text`: `%%` is `%`, and every other character is
/// itself. `None` for a `%` that starts anything but `%%`, which `cmd` would
/// read as a variable reference.
#[logic(open)]
#[variant(text.len())]
pub fn cmd_read(text: Seq<char>) -> Option<Seq<char>> {
    pearlite! {
        if text.len() == 0 {
            Some(Seq::empty())
        } else if text[0] != '%' {
            prepended(text[0], cmd_read(text.tail()))
        } else if text.len() >= 2 && text[1] == '%' {
            prepended('%', cmd_read(text.tail().tail()))
        } else {
            None
        }
    }
}

/// How [`crate::cmd_escape`] writes `character`.
#[logic(open)]
pub fn cmd_escape_char(character: char) -> Seq<char> {
    pearlite! {
        if character == '%' {
            Seq::singleton('%').concat(Seq::singleton('%'))
        } else {
            Seq::singleton(character)
        }
    }
}

/// How [`crate::cmd_escape`] writes `text`.
#[logic(open)]
pub fn cmd_escaped(text: Seq<char>) -> Seq<char> {
    pearlite! { text.flat_map(|character: char| cmd_escape_char(character)) }
}
