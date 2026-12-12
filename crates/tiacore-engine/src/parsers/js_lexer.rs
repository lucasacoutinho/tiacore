pub(super) enum Token<'a> {
    Word(&'a str),
    String(&'a str),
    Symbol(u8),
    Template(Vec<&'a str>, Vec<Token<'a>>),
    Other,
}

fn identifier(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 128
}

fn quoted(bytes: &[u8], mut index: usize, quote: u8) -> Option<usize> {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if bytes.get(index + 1..index + 3) == Some(b"\r\n") => index += 3,
            b'\\' => index += 2,
            byte if byte == quote => return Some(index),
            b'\r' | b'\n' => return None,
            _ => index += 1,
        }
    }
    None
}

fn regex_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    let mut in_class = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return Some(index),
            b'\r' | b'\n' => return None,
            _ => {}
        }
        index += 1;
    }
    None
}

#[derive(Clone, Copy)]
pub(super) enum UnterminatedRegex {
    TreatAsSlash,
    Reject,
}

pub(super) fn lex(source: &str, policy: UnterminatedRegex) -> Option<Vec<Token<'_>>> {
    let mut offset = 0;
    let mut tokens = Vec::new();
    lex_code(source, &mut offset, &mut tokens, 0, policy)?;
    Some(tokens)
}

fn lex_template<'a>(
    source: &'a str,
    index: &mut usize,
    depth: usize,
    policy: UnterminatedRegex,
) -> Option<Token<'a>> {
    if depth > 128 {
        return None;
    }
    let bytes = source.as_bytes();
    let mut part = *index;
    let mut parts = Vec::new();
    let mut expressions = Vec::new();
    while let Some(&byte) = bytes.get(*index) {
        *index += 1;
        match byte {
            b'\\' => *index += 1,
            b'$' if bytes.get(*index) == Some(&b'{') => {
                parts.push(&source[part..*index - 1]);
                *index += 1;
                expressions.push(Token::Symbol(b'{'));
                lex_code(source, index, &mut expressions, depth, policy)?;
                expressions.push(Token::Symbol(b'}'));
                part = *index;
            }
            b'`' => {
                parts.push(&source[part..*index - 1]);
                return Some(Token::Template(parts, expressions));
            }
            _ => {}
        }
    }
    None
}

fn lex_code<'a>(
    source: &'a str,
    offset: &mut usize,
    tokens: &mut Vec<Token<'a>>,
    depth: usize,
    policy: UnterminatedRegex,
) -> Option<()> {
    let bytes = source.as_bytes();
    let mut index = *offset;
    let mut delimiters = Vec::new();
    while index < bytes.len() {
        let start = index;
        let byte = bytes[index];
        index += 1;
        match byte {
            byte if byte.is_ascii_whitespace() => {}
            b'#' if start == 0 && bytes.get(index) == Some(&b'!') => {
                index = source.find('\n').unwrap_or(bytes.len());
            }
            b'/' if bytes.get(index) == Some(&b'/') => {
                index += bytes[index..]
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .unwrap_or(bytes.len() - index);
            }
            b'/' if bytes.get(index) == Some(&b'*') => {
                index += 1;
                index += source[index..].find("*/")? + 2;
            }
            b'/' if matches!(
                tokens.last(),
                None | Some(
                    Token::Symbol(
                        b'=' | b'(' | b'[' | b':' | b',' | b';' | b'!' | b'?' | b'&' | b'|' | b'{'
                    ) | Token::Word("return" | "throw" | "case")
                )
            ) =>
            {
                if let Some(end) = regex_end(bytes, index) {
                    index = end + 1;
                    while bytes.get(index).is_some_and(u8::is_ascii_alphabetic) {
                        index += 1;
                    }
                    tokens.push(Token::Other);
                } else {
                    match policy {
                        UnterminatedRegex::TreatAsSlash => tokens.push(Token::Symbol(byte)),
                        UnterminatedRegex::Reject => return None,
                    }
                }
            }
            b'"' | b'\'' => {
                let end = quoted(bytes, index, byte)?;
                tokens.push(Token::String(&source[index..end]));
                index = end + 1;
            }
            b'`' => tokens.push(lex_template(source, &mut index, depth + 1, policy)?),
            b'{' | b'(' | b'[' => {
                delimiters.push(match byte {
                    b'{' => b'}',
                    b'(' => b')',
                    _ => b']',
                });
                tokens.push(Token::Symbol(byte));
            }
            b'}' if depth > 0 && delimiters.is_empty() => {
                *offset = index;
                return Some(());
            }
            b'}' | b')' | b']' => {
                if delimiters.pop() != Some(byte) {
                    return None;
                }
                tokens.push(Token::Symbol(byte));
            }
            byte if identifier(byte) => {
                while bytes.get(index).is_some_and(|byte| identifier(*byte)) {
                    index += 1;
                }
                tokens.push(Token::Word(&source[start..index]));
            }
            _ => tokens.push(Token::Symbol(byte)),
        }
    }
    (depth == 0 && delimiters.is_empty()).then_some(())
}

pub(super) fn from_clause<'a>(tokens: &[Token<'a>]) -> Option<&'a str> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Symbol(b'{') => depth += 1,
            Token::Symbol(b'}') if depth > 0 => depth -= 1,
            Token::Word("from") if depth == 0 => {
                if let Some(Token::String(value)) = tokens.get(index + 1) {
                    return Some(value);
                }
            }
            Token::Symbol(b';' | b'(' | b'=') | Token::Word("import" | "export") if depth == 0 => {
                break
            }
            _ => {}
        }
    }
    None
}

pub(super) fn string_value(text: &str) -> Option<String> {
    if !text.contains('\\') {
        return Some(text.into());
    }
    let mut chars = text.chars().peekable();
    let mut units = Vec::with_capacity(text.len());
    while let Some(mut character) = chars.next() {
        if character == '\\' {
            character = match chars.next()? {
                '\n' | '\u{2028}' | '\u{2029}' => continue,
                '\r' => {
                    chars.next_if_eq(&'\n');
                    continue;
                }
                'b' => '\u{0008}',
                'f' => '\u{000c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'v' => '\u{000b}',
                digit @ '0'..='7' => {
                    let mut value = digit.to_digit(8)? as u16;
                    let extra = if value < 4 { 2 } else { 1 };
                    for _ in 0..extra {
                        let Some(digit) = chars.next_if(|next| matches!(next, '0'..='7')) else {
                            break;
                        };
                        value = value * 8 + digit.to_digit(8)? as u16;
                    }
                    units.push(value);
                    continue;
                }
                'u' if chars.next_if_eq(&'{').is_some() => {
                    let mut value = 0u32;
                    let mut seen = false;
                    loop {
                        let next = chars.next()?;
                        if next == '}' {
                            break;
                        }
                        value = value.checked_mul(16)?.checked_add(next.to_digit(16)?)?;
                        seen = true;
                    }
                    if !seen {
                        return None;
                    }
                    char::from_u32(value)?
                }
                escaped @ ('x' | 'u') => {
                    let length = if escaped == 'x' { 2 } else { 4 };
                    let mut unit = 0;
                    for _ in 0..length {
                        unit = unit * 16 + chars.next()?.to_digit(16)? as u16;
                    }
                    units.push(unit);
                    continue;
                }
                escaped => escaped,
            };
        }
        units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    }
    Some(String::from_utf16_lossy(&units))
}
