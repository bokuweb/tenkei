//! Find SQL updates of one table and the columns their WHERE clause pins.
//!
//! This reads enough SQL to answer that question without choosing a dialect.
//! When a condition is unclear, it counts as missing.

use super::ConflictKey;

#[derive(Debug, PartialEq)]
pub(super) enum Token {
    /// A keyword or an unquoted name, in lowercase.
    Word(String),
    /// A quoted name, in lowercase. Never a keyword.
    Name(String),
    Symbol(&'static str),
    /// A string, number, bind parameter or format placeholder.
    Value,
    Group(Vec<Token>),
}

use Token::{Group, Name, Symbol, Value, Word};

pub(super) fn parse(text: &str) -> Vec<Token> {
    let mut open = vec![Vec::new()];
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let word = |s: &str| {
            s.find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(s.len())
        };
        let until = |s: &str, end: &str| s.find(end).map_or(s.len(), |i| i + end.len());
        let (token, len) = match c {
            _ if rest.starts_with("--") => (None, until(rest, "\n")),
            _ if rest.starts_with("/*") => (None, until(rest, "*/")),
            '(' => {
                open.push(Vec::new());
                (None, 1)
            }
            ')' => {
                if open.len() > 1 {
                    close(&mut open);
                }
                (None, 1)
            }
            '\'' | '"' | '`' => {
                let (value, len) = quoted(rest, c);
                let token = if c == '\'' { Value } else { Name(value) };
                (Some(token), len)
            }
            '{' if rest.contains('}') => (Some(Value), until(rest, "}")),
            '?' => (Some(Value), 1 + word(&rest[1..])),
            '$' | '@' | ':' if word(&rest[1..]) > 0 => (Some(Value), 1 + word(&rest[1..])),
            _ if c.is_ascii_digit() => (Some(Value), word(rest)),
            _ if c.is_alphabetic() || c == '_' => {
                let len = word(rest);
                (Some(Word(rest[..len].to_lowercase())), len)
            }
            _ if c.is_whitespace() => (None, c.len_utf8()),
            _ => {
                let symbol = [
                    "::", "<=", ">=", "!=", "<>", "==", ":=", "||", "&&", "=", ".", ",", ";",
                ]
                .into_iter()
                .find(|s| rest.starts_with(s));
                // Other operators only need to keep their neighbors apart.
                let len = symbol.map_or(c.len_utf8(), str::len);
                let symbol = match symbol {
                    Some("==" | ":=") => "=",
                    Some(symbol) => symbol,
                    None => "other",
                };
                (Some(Symbol(symbol)), len)
            }
        };
        open.last_mut().unwrap().extend(token);
        rest = &rest[len..];
    }
    // A statement assembled at runtime can end inside a group.
    while open.len() > 1 {
        close(&mut open);
    }
    open.pop().unwrap()
}

fn close(open: &mut Vec<Vec<Token>>) {
    let group = Group(open.pop().unwrap());
    open.last_mut().unwrap().push(group);
}

// A doubled quote stands for itself.
fn quoted(text: &str, quote: char) -> (String, usize) {
    let mut value = String::new();
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        if c == quote && chars.next_if(|(_, next)| *next == quote).is_none() {
            return (value, i + 1);
        }
        value.extend(c.to_lowercase());
    }
    (value, text.len())
}

/// A plain INSERT lets the database surface every conflict. Only check
/// statements that explicitly choose to handle a conflict.
pub(super) fn wrong_conflict_key(tokens: &[Token], table: &str, key: &ConflictKey) -> bool {
    tokens.split(|t| *t == Symbol(";")).any(|statement| {
        statement.iter().enumerate().any(|(i, token)| {
            if let Group(inner) = token {
                return wrong_conflict_key(inner, table, key);
            }
            is(token, "on")
                && statement.get(i + 1).is_some_and(|t| is(t, "conflict"))
                && statement[..i].iter().any(|t| is(t, "insert"))
                && inserted(&statement[..i], table).is_some()
                && !match (key, &statement[i + 2..]) {
                    (ConflictKey::Columns(key), [Group(columns), ..]) => matches_key(columns, key),
                    (ConflictKey::Any, [action, result, ..]) => {
                        is(action, "do") && is(result, "nothing")
                    }
                    _ => false,
                }
        })
    })
}

/// Unique index inference ignores column order. Expressions and constraint
/// names require schema information and cannot establish a match here.
fn matches_key(columns: &[Token], key: &[String]) -> bool {
    let mut expected: std::collections::BTreeSet<_> =
        key.iter().map(|c| c.to_lowercase()).collect();
    for field in columns.split(|t| *t == Symbol(",")) {
        let [column] = field else { return false };
        if !name(column).is_some_and(|c| expected.remove(c)) {
            return false;
        }
    }
    expected.is_empty()
}

/// For each update of `table`, list the guard columns its WHERE clause leaves open.
pub(super) fn updates<'a>(
    tokens: &[Token],
    table: &str,
    guards: &'a [String],
) -> Vec<Vec<&'a str>> {
    let mut found = Vec::new();
    for statement in tokens.split(|t| *t == Symbol(";")) {
        for (i, token) in statement.iter().enumerate() {
            if let Group(inner) = token {
                found.extend(updates(inner, table, guards));
            } else if is(token, "update")
                && let Some((names, condition)) = update(statement, i, &table.to_lowercase())
            {
                let reread = reads(statement, &table.to_lowercase());
                found.push(
                    guards
                        .iter()
                        .map(String::as_str)
                        .filter(|column| !pinned(condition, &column.to_lowercase(), &names, reread))
                        .collect(),
                );
            }
        }
    }
    found
}

/// Return the names that refer to `table` and the WHERE clause, which can be empty.
fn update<'a>(
    statement: &'a [Token],
    at: usize,
    table: &str,
) -> Option<(Vec<&'a str>, &'a [Token])> {
    let (before, after) = (&statement[..at], &statement[at + 1..]);
    // MySQL's ON DUPLICATE KEY UPDATE has neither SET nor WHERE.
    if before.last().is_some_and(|t| is(t, "key")) {
        return Some((inserted(before, table)?, &[]));
    }
    let set = after
        .iter()
        .position(|t| is(t, "set") || is(t, "update"))
        .filter(|&i| is(&after[i], "set"))?;
    let assignments = &after[set + 1..];
    // Prose can contain "update" and "set", but not an assignment.
    let assigned = match assignments.first() {
        None | Some(Value | Group(_)) => true,
        Some(_) => path(assignments).is_some_and(|(_, rest)| rest.first() == Some(&Symbol("="))),
    };
    if !assigned {
        return None;
    }
    let names = if set == 0 && before.last().is_some_and(|t| is(t, "do")) {
        inserted(before, table)?
    } else {
        target(&after[..set], table)?
    };
    // A joined update can leave the state table unchanged.
    let mut columns = assignments
        .split(|t| *t == Symbol(","))
        .filter_map(path)
        .filter(|(_, rest)| rest.first() == Some(&Symbol("=")))
        .map(|(parts, _)| parts)
        .peekable();
    if columns.peek().is_some()
        && columns.all(|parts| matches!(parts[..], [.., owner, _] if !names.contains(&owner)))
    {
        return None;
    }
    let condition = assignments
        .iter()
        .position(|t| is(t, "where"))
        .map_or(&[][..], |i| &assignments[i + 1..]);
    let end = condition
        .iter()
        .position(|t| {
            ["returning", "order", "limit"]
                .iter()
                .any(|word| is(t, word))
        })
        .unwrap_or(condition.len());
    Some((names, &condition[..end]))
}

/// The names of an INSERT's destination. Tables after it are only read.
fn inserted<'a>(before: &'a [Token], table: &str) -> Option<Vec<&'a str>> {
    let into = before.iter().rposition(|t| is(t, "into"))?;
    named(&before[into + 1..], table)
}

/// Find `table` among the tables of an UPDATE.
fn target<'a>(mut tokens: &'a [Token], table: &str) -> Option<Vec<&'a str>> {
    while !tokens.is_empty() {
        if let Some(names) = named(tokens, table) {
            return Some(names);
        }
        tokens = path(tokens).map_or(&tokens[1..], |(_, rest)| rest);
    }
    None
}

/// Read `table` and its optional alias from the start of the tokens.
fn named<'a>(tokens: &'a [Token], table: &str) -> Option<Vec<&'a str>> {
    let (parts, rest) = path(tokens)?;
    let last = *parts.last().filter(|name| **name == table)?;
    let alias = match rest {
        [keyword, alias, ..] if is(keyword, "as") => name(alias),
        [alias, ..] => name(alias),
        [] => None,
    };
    Some(std::iter::once(last).chain(alias).collect())
}

/// Whether the statement also selects from `table`, directly or in a subquery.
fn reads(tokens: &[Token], table: &str) -> bool {
    tokens.iter().enumerate().any(|(i, token)| match token {
        Group(inner) => reads(inner, table),
        _ => {
            (is(token, "from") || is(token, "join") || *token == Symbol(","))
                && named(&tokens[i + 1..], table).is_some()
        }
    })
}

/// Whether the condition can only hold when `column` equals a supplied value.
fn pinned(condition: &[Token], column: &str, table: &[&str], reread: bool) -> bool {
    if condition
        .iter()
        .any(|t| *t == Symbol("||") || ["or", "xor", "case"].iter().any(|word| is(t, word)))
    {
        return false;
    }
    let refers = |parts: &[&str]| match parts {
        [name] => *name == column,
        [.., owner, name] => *name == column && table.contains(owner),
        [] => false,
    };
    let own = |side: &[Token]| {
        path(side).is_some_and(|(parts, rest)| {
            refers(&parts) && (rest.is_empty() || rest[0] == Symbol("::"))
        })
    };
    // A row can compare several columns at once.
    let compares = |side: &[Token]| match side {
        [Group(row)] => row.split(|t| *t == Symbol(",")).any(own),
        _ => own(side),
    };
    // Reading the current value again would accept a stale request.
    let supplied = |side: &[Token]| {
        let joined = side.contains(&Symbol(".")) || path(side).is_some_and(|(_, r)| r.is_empty());
        !mentions(side, &refers) && !selects(side) && !(reread && joined)
    };
    condition
        .split(|t| is(t, "and") || *t == Symbol("&&"))
        .any(|part| {
            if let [Group(inner)] = part {
                return pinned(inner, column, table, reread);
            }
            if let Some(i) = part.iter().position(|t| is(t, "in")) {
                return compares(&part[..i]) && supplied(&part[i + 1..]);
            }
            let mut sides = part.split(|t| *t == Symbol("="));
            match (sides.next(), sides.next(), sides.next()) {
                (Some(left), Some(right), None) => {
                    compares(left) && supplied(right) || compares(right) && supplied(left)
                }
                _ => false,
            }
        })
}

fn mentions(mut tokens: &[Token], refers: &dyn Fn(&[&str]) -> bool) -> bool {
    while let Some(token) = tokens.first() {
        if let Group(inner) = token
            && mentions(inner, refers)
        {
            return true;
        }
        tokens = match path(tokens) {
            Some((parts, _)) if refers(&parts) => return true,
            Some((_, rest)) => rest,
            None => &tokens[1..],
        };
    }
    false
}

fn selects(tokens: &[Token]) -> bool {
    tokens.iter().any(|t| match t {
        Group(inner) => selects(inner),
        _ => is(t, "select"),
    })
}

fn is(token: &Token, keyword: &str) -> bool {
    matches!(token, Word(word) if word == keyword)
}

fn name(token: &Token) -> Option<&str> {
    match token {
        Word(name) | Name(name) => Some(name),
        _ => None,
    }
}

/// Split a possibly qualified name from the tokens after it.
fn path(tokens: &[Token]) -> Option<(Vec<&str>, &[Token])> {
    let mut parts = vec![name(tokens.first()?)?];
    let mut rest = &tokens[1..];
    while let [Symbol("."), next, ..] = rest
        && let Some(part) = name(next)
    {
        parts.push(part);
        rest = &rest[2..];
    }
    Some((parts, rest))
}
