use super::js_lexer::{from_clause, lex, string_value, Token, UnterminatedRegex};

fn type_only(tokens: &[Token<'_>]) -> bool {
    use Token::{Symbol, Word};
    match tokens {
        // "import type from ..." binds a value named type.
        [Word("type"), Word("from"), Token::String(_), ..] => false,
        [Word("type"), Word(_) | Symbol(b'{' | b'*'), ..] => true,
        [Symbol(b'{'), rest @ ..] => {
            let end = rest
                .iter()
                .position(|t| matches!(t, Symbol(b'}')))
                .unwrap_or(rest.len());
            let mut bindings = rest[..end]
                .split(|t| matches!(t, Symbol(b',')))
                .filter(|s| !s.is_empty())
                .peekable();
            bindings.peek().is_some()
                && bindings.all(|binding| {
                    matches!(binding, [Word("type"), Word(_), ..])
                        && !matches!(binding, [Word("type"), Word("as"), Word(_)])
                })
        }
        _ => false,
    }
}

fn collect(tokens: &[Token<'_>], found: &mut Vec<String>) -> Option<()> {
    use Token::{String as Literal, Symbol, Template, Word};
    for (index, token) in tokens.iter().enumerate() {
        let rest = &tokens[index + 1..];
        if let Template(_, expressions) = token {
            collect(expressions, found)?;
        }
        if index > 0 && matches!(tokens[index - 1], Symbol(b'.')) {
            continue;
        }
        let argument = match (token, rest) {
            (Word("import"), [Literal(value), ..]) => Some(*value),
            (
                Word("import"),
                [Symbol(b'.'), Word("source" | "defer"), Symbol(b'('), argument, Symbol(b')' | b','), ..],
            )
            | (Word("import"), [Symbol(b'('), argument, Symbol(b')' | b','), ..]) => match argument
            {
                Literal(value) => Some(*value),
                Template(parts, _) if parts.len() == 1 => Some(parts[0]),
                _ => None,
            },
            (Word("import"), [Symbol(b'.' | b'(' | b':'), ..]) => None,
            (Word("import" | "export"), _) if type_only(rest) => None,
            (
                Word("import"),
                [Word(_), Symbol(b'='), Word("require"), Symbol(b'('), Literal(value), ..],
            ) => Some(*value),
            (Word("import"), [Word(_) | Symbol(b'{' | b'*'), ..]) => Some(from_clause(rest)?),
            (Word("import"), []) => return None,
            (Word("export"), [Symbol(b'*'), ..]) => Some(from_clause(rest)?),
            (Word("export"), [Symbol(b'{'), ..]) => from_clause(rest),
            _ => None,
        };
        if let Some(value) = argument {
            found.push(string_value(value)?);
        }
    }
    Some(())
}

/// Only runtime imports count. A failed scan must force full execution.
pub fn specifiers(source: &str) -> Option<Vec<String>> {
    let tokens = lex(source, UnterminatedRegex::Reject)?;
    let mut found = Vec::new();
    collect(&tokens, &mut found)?;
    Some(found)
}
