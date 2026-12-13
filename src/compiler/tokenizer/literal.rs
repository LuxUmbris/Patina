use super::TokenType;
use super::scanner::{Base, Literal, Quote};
use std::borrow::Cow;
use std::num::IntErrorKind;
use std::str::Chars;

pub(super) fn decode(kind: Literal<'_>, spelling: &str, suffix: &str) -> Result<TokenType, String> {
    if suffix == "_" {
        return Err("`_` is not a valid literal suffix".into());
    }
    match kind {
        Literal::Integer { digits: false, .. } => {
            Err("Expected digits after integer base prefix".into())
        }
        Literal::Integer {
            base: Base::Decimal,
            ..
        } if matches!(suffix, "f16" | "f32" | "f64" | "f128") => float(spelling),
        Literal::Integer { base, .. } => integer(spelling, base),
        Literal::Float {
            exponent_valid: false,
            ..
        } => Err("Expected exponent digits".into()),
        Literal::Float {
            base: Base::Decimal,
            ..
        } => float(spelling),
        Literal::Float { .. } => Err("Non-decimal floating-point literal".into()),
        Literal::Quoted {
            body: Some(body),
            quote,
            raw,
        } => quoted(body, quote, raw).map_err(|error| format!("Invalid literal: {error:?}")),
        Literal::Quoted { raw: true, .. } => {
            Err("Invalid or unterminated raw string literal".into())
        }
        Literal::Quoted { .. } => Err("Unterminated quoted literal".into()),
    }
}

fn integer(spelling: &str, base: Base) -> Result<TokenType, String> {
    let digits = if base == Base::Decimal {
        spelling
    } else {
        &spelling[2..]
    };
    let digits = strip_separators(digits);
    let radix = base as u32;
    match u128::from_str_radix(&digits, radix) {
        Ok(value) => Ok(TokenType::UintLiteral(value)),
        Err(err)
            if *err.kind() == IntErrorKind::PosOverflow
                && digits.chars().all(|c| c.is_digit(radix)) =>
        {
            Ok(TokenType::BigUintLiteral(spelling.to_owned()))
        }
        Err(_) => Err(format!("Invalid digit in base-{radix} integer literal")),
    }
}

fn float(text: &str) -> Result<TokenType, String> {
    strip_separators(text)
        .parse()
        .map(TokenType::FloatLiteral)
        .map_err(|_| "Invalid floating-point literal".into())
}

fn strip_separators(text: &str) -> Cow<'_, str> {
    if text.contains('_') {
        Cow::Owned(text.replace('_', ""))
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

#[derive(Debug)]
enum EscapeError {
    ZeroChars,
    MoreThanOneChar,
    LoneSlash,
    InvalidEscape,
    BareCarriageReturn,
    BareCarriageReturnInRawString,
    EscapeOnlyChar,
    TooShortHexEscape,
    InvalidCharInHexEscape,
    OutOfRangeHexEscape,
    NoBraceInUnicodeEscape,
    InvalidCharInUnicodeEscape,
    EmptyUnicodeEscape,
    UnclosedUnicodeEscape,
    LeadingUnderscoreUnicodeEscape,
    OverlongUnicodeEscape,
    LoneSurrogateUnicodeEscape,
    OutOfRangeUnicodeEscape,
    UnicodeEscapeInByte,
    NonAsciiCharInByte,
    NulInCStr,
}

#[derive(Clone, Copy)]
enum Encoding {
    Text,
    Bytes,
    C,
}

// A C string can mix UTF-8 scalar values with arbitrary bytes from `\xNN`.
enum Unit {
    Scalar(char),
    Byte(u8),
}

impl Encoding {
    fn scalar(self, c: char) -> Result<Unit, EscapeError> {
        match self {
            Self::Bytes if !c.is_ascii() => Err(EscapeError::NonAsciiCharInByte),
            Self::C if c == '\0' => Err(EscapeError::NulInCStr),
            _ => Ok(Unit::Scalar(c)),
        }
    }

    fn escape(self, chars: &mut Chars<'_>) -> Result<Unit, EscapeError> {
        use EscapeError::*;
        let c = match chars.next().ok_or(LoneSlash)? {
            '\\' => '\\',
            '\'' => '\'',
            '"' => '"',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => '\0',
            'x' => {
                let mut byte = 0;
                for _ in 0..2 {
                    let digit = chars
                        .next()
                        .ok_or(TooShortHexEscape)?
                        .to_digit(16)
                        .ok_or(InvalidCharInHexEscape)? as u8;
                    byte = byte * 16 + digit;
                }
                return match self {
                    Self::Text if !byte.is_ascii() => Err(OutOfRangeHexEscape),
                    Self::C if byte == 0 => Err(NulInCStr),
                    Self::Text => Ok(Unit::Scalar(char::from(byte))),
                    Self::Bytes | Self::C => Ok(Unit::Byte(byte)),
                };
            }
            'u' => {
                let value = unicode_value(chars)?;
                if matches!(self, Self::Bytes) {
                    return Err(UnicodeEscapeInByte);
                }
                if value > u32::from(char::MAX) {
                    return Err(OutOfRangeUnicodeEscape);
                }
                char::from_u32(value).ok_or(LoneSurrogateUnicodeEscape)?
            }
            _ => return Err(InvalidEscape),
        };
        self.scalar(c)
    }
}

fn quoted(body: &str, quote: Quote, raw: bool) -> Result<TokenType, EscapeError> {
    use EscapeError::*;
    match quote {
        Quote::Char | Quote::Byte => {
            let encoding = if matches!(quote, Quote::Char) {
                Encoding::Text
            } else {
                Encoding::Bytes
            };
            let mut chars = body.chars();
            let value = match chars.next().ok_or(ZeroChars)? {
                '\\' => encoding.escape(&mut chars),
                '\r' => Err(BareCarriageReturn),
                '\t' | '\n' | '\'' => Err(EscapeOnlyChar),
                c => encoding.scalar(c),
            }?;
            if chars.next().is_some() {
                return Err(MoreThanOneChar);
            }
            Ok(match (quote, value) {
                (Quote::Char, Unit::Scalar(c)) => TokenType::CharLiteral(c),
                (Quote::Byte, Unit::Scalar(c)) => TokenType::ByteLiteral(c as u8),
                (Quote::Byte, Unit::Byte(b)) => TokenType::ByteLiteral(b),
                _ => unreachable!("text encoding returns scalars"),
            })
        }
        Quote::Text => {
            let body = normalize_newlines(body);
            let mut text = String::new();
            string_units(&body, raw, Encoding::Text, |unit| match unit {
                Unit::Scalar(c) => text.push(c),
                Unit::Byte(_) => unreachable!("text encoding returns scalars"),
            })?;
            Ok(TokenType::StringLiteral(text))
        }
        Quote::Bytes | Quote::C => {
            let body = normalize_newlines(body);
            let encoding = if matches!(quote, Quote::Bytes) {
                Encoding::Bytes
            } else {
                Encoding::C
            };
            let mut bytes = Vec::new();
            string_units(&body, raw, encoding, |unit| match unit {
                Unit::Scalar(c) => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                Unit::Byte(b) => bytes.push(b),
            })?;
            Ok(if matches!(quote, Quote::Bytes) {
                TokenType::ByteStringLiteral(bytes)
            } else {
                TokenType::CStringLiteral(bytes)
            })
        }
    }
}

fn string_units(
    body: &str,
    raw: bool,
    encoding: Encoding,
    mut push: impl FnMut(Unit),
) -> Result<(), EscapeError> {
    use EscapeError::*;
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        let unit = match c {
            '\r' if raw => return Err(BareCarriageReturnInRawString),
            '\r' => return Err(BareCarriageReturn),
            '"' if !raw => return Err(EscapeOnlyChar),
            '\\' if !raw => {
                if let Some(after_newline) = chars.as_str().strip_prefix('\n') {
                    // Continuations eat only these four ASCII whitespace
                    // characters. As before, continuation warnings aren't emitted.
                    chars = after_newline
                        .trim_start_matches([' ', '\t', '\n', '\r'])
                        .chars();
                    continue;
                }
                encoding.escape(&mut chars)?
            }
            c => encoding.scalar(c)?,
        };
        push(unit);
    }
    Ok(())
}

fn unicode_value(chars: &mut Chars<'_>) -> Result<u32, EscapeError> {
    use EscapeError::*;
    if chars.next() != Some('{') {
        return Err(NoBraceInUnicodeEscape);
    }
    let mut digits = 0usize;
    let mut value = 0;
    for c in chars {
        match c {
            '}' if digits == 0 => return Err(EmptyUnicodeEscape),
            '}' if digits > 6 => return Err(OverlongUnicodeEscape),
            '}' => return Ok(value),
            '_' if digits == 0 => return Err(LeadingUnderscoreUnicodeEscape),
            '_' => (),
            c => {
                let digit = c.to_digit(16).ok_or(InvalidCharInUnicodeEscape)?;
                // Keep scanning overlong escapes to detect malformed syntax,
                // without letting accumulation overflow.
                digits += 1;
                if digits <= 6 {
                    value = value * 16 + digit;
                }
            }
        }
    }
    Err(UnclosedUnicodeEscape)
}
