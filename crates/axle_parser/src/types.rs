use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{AxleType, GenericParam};
use axle_lexer::token::primitive_ty as prim;
use axle_lexer::Token;

/// Try to decode `i8x16` / `i32x4` / `f64x2` / … and friends as a
/// SIMD vector type. Returns `None` for any identifier that
/// doesn't fit the `<scalar><digits>` shape so the caller can
/// fall through to the regular `Named` resolution.
///
/// Only the lane sizes LLVM accepts at the IR level
/// (and that map to a real CPU register on the supported
/// targets) are recognised — 2 / 4 / 8 / 16 / 32 / 64 lanes
/// covering the SSE/AVX/AVX-512 widths. A 5-lane or 100-lane
/// vector is a typo, not a SIMD intent.
fn parse_simd_sugar(name: &str) -> Option<AxleType> {
    let (lane_str, lanes_str) = name.split_once('x')?;
    let lane = match lane_str {
        prim::I8 => AxleType::I8,
        prim::I16 => AxleType::I16,
        prim::I32 => AxleType::I32,
        prim::I64 => AxleType::I64,
        prim::F32 => AxleType::F32,
        prim::F64 => AxleType::F64,
        _ => return None,
    };
    let lanes: u32 = lanes_str.parse().ok()?;
    if !matches!(lanes, 2 | 4 | 8 | 16 | 32 | 64) {
        return None;
    }
    Some(AxleType::Simd {
        lane: Box::new(lane),
        lanes,
    })
}

impl Parser {
    /// Parse type annotation (with suffixes like [] and | null)
    pub fn parse_type(&mut self) -> Result<AxleType, ParseError> {
        let mut ty = self.parse_base_type()?;

        ty = self.parse_array_suffix(ty)?;

        // Nullable suffix: `T | null`. Only `| null` is a nullable
        // marker; a `|` followed by anything else (a multi-catch union
        // `X | Y`) is left for the caller to consume.
        if self.check(&Token::Pipe) && matches!(self.peek_ahead(1), Token::Null) {
            self.advance(); // `|`
            self.advance(); // `null`
            ty = AxleType::Nullable(Box::new(ty));
        }

        Ok(ty)
    }

    /// Parse base type (primitives or named)
    pub fn parse_base_type(&mut self) -> Result<AxleType, ParseError> {
        match self.peek().clone() {
            Token::TypeI8 => {
                self.advance();
                Ok(AxleType::I8)
            }
            Token::TypeI16 => {
                self.advance();
                Ok(AxleType::I16)
            }
            Token::TypeI32 => {
                self.advance();
                Ok(AxleType::I32)
            }
            Token::TypeI64 => {
                self.advance();
                Ok(AxleType::I64)
            }
            Token::TypeF32 => {
                self.advance();
                Ok(AxleType::F32)
            }
            Token::TypeF64 => {
                self.advance();
                Ok(AxleType::F64)
            }
            Token::TypeBoolean => {
                self.advance();
                Ok(AxleType::Boolean)
            }
            Token::TypeChar => {
                self.advance();
                Ok(AxleType::Char)
            }
            Token::TypeString => {
                self.advance();
                Ok(AxleType::String)
            }
            Token::Void => {
                self.advance();
                Ok(AxleType::Void)
            }
            Token::Auto => {
                self.advance();
                // Type inference: use Inferred to indicate type should be inferred from initializer
                Ok(AxleType::Inferred)
            }
            Token::Ptr => {
                // `ptr` (opaque) or `ptr<T>` (typed). The element
                // type only constrains Axle-side type checking;
                // both lower to LLVM opaque `ptr`. Reading or
                // writing through a pointer requires an
                // `unsafe { }` block.
                self.advance();
                if matches!(self.peek(), Token::Less) {
                    self.expect(Token::Less)?;
                    let inner = self.parse_type()?;
                    self.expect(Token::Greater)?;
                    Ok(AxleType::Pointer(Some(Box::new(inner))))
                } else {
                    Ok(AxleType::Pointer(None))
                }
            }
            Token::LParen => {
                // Tuple type: (i32, f64)
                self.advance();
                let mut types = vec![self.parse_type()?];
                while self.match_token(&Token::Comma) {
                    types.push(self.parse_type()?);
                }
                self.expect(Token::RParen)?;
                Ok(AxleType::Tuple(types))
            }
            Token::Identifier(name) => {
                let name = name.clone();
                self.advance();
                // SIMD vector sugar : `i8x16` / `i32x4` / `f64x2`
                // and friends. The lexer's identifier regex eats
                // the whole word (`i8x16` is longer than the `i8`
                // token), so we re-parse the shape here. Only the
                // numeric primitives + plausible lane counts are
                // accepted ; anything else falls through to the
                // normal `Named` path so the diagnostic lands on
                // the user's actual misspelling.
                if let Some(simd) = parse_simd_sugar(&name) {
                    return Ok(simd);
                }
                let generic_args = self.maybe_parse_type_args()?;
                Ok(AxleType::Named { name, generic_args })
            }
            _ => Err(self.error("Expected type")),
        }
    }

    /// Parse optional type arguments: <T, U>
    pub fn maybe_parse_type_args(&mut self) -> Result<Vec<AxleType>, ParseError> {
        if !self.match_token(&Token::Less) {
            return Ok(vec![]);
        }

        let mut args = vec![];
        loop {
            args.push(self.parse_type()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(Token::Greater)?;
        Ok(args)
    }

    /// Parse optional generic parameters: <T, U: Comparable>
    pub fn maybe_parse_generic_params(&mut self) -> Result<Vec<GenericParam>, ParseError> {
        if !self.match_token(&Token::Less) {
            return Ok(vec![]);
        }

        let mut params = vec![];
        loop {
            let name = self.expect_identifier()?;
            let span = self.current_span();
            let constraints = if self.match_token(&Token::Colon) {
                self.parse_identifier_list()?
            } else {
                vec![]
            };
            params.push(GenericParam {
                name,
                constraints,
                span,
            });
            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(Token::Greater)?;
        Ok(params)
    }

    /// Parse comma-separated identifier list
    pub fn parse_identifier_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut list = vec![self.expect_identifier()?];
        while self.match_token(&Token::Comma) {
            list.push(self.expect_identifier()?);
        }
        Ok(list)
    }

    /// Parse C-style array suffix: type[] or type[size]
    /// Consumes [size] and returns updated type with Array wrapper
    pub fn parse_array_suffix(&mut self, mut base_type: AxleType) -> Result<AxleType, ParseError> {
        use axle_ast::ExpressionKind;

        while self.check(&Token::LBracket) {
            self.advance();
            let size = if !self.check(&Token::RBracket) {
                let size_expr = self.parse_expression()?;
                match &size_expr.kind {
                    ExpressionKind::IntLiteral(n) => u64::try_from(*n)
                        .map_err(|_| self.error("Array size must be non-negative"))?,
                    _ => {
                        return Err(self.error(
                            "Array size must be an integer literal, not a computed expression",
                        ));
                    }
                }
            } else {
                0 // Marker for unsized array
            };
            self.expect(Token::RBracket)?;
            base_type = AxleType::Array {
                element_type: Box::new(base_type),
                size: if size > 0 { Some(size) } else { None },
            };
        }
        Ok(base_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_lexer::tokenize;

    fn parse_type_ok(source: &str) -> AxleType {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser.parse_type().expect("Parse failed")
    }

    #[test]
    fn test_parse_int() {
        let ty = parse_type_ok("i32");
        assert_eq!(ty, AxleType::I32);
    }

    #[test]
    fn test_parse_array() {
        let ty = parse_type_ok("i32[10]");
        assert!(matches!(ty, AxleType::Array { size: Some(10), .. }));
    }

    #[test]
    fn test_parse_pointer() {
        let ty = parse_type_ok("ptr<i32>");
        assert!(matches!(ty, AxleType::Pointer(_)));
    }

    #[test]
    fn test_parse_named_type() {
        let ty = parse_type_ok("ArrayList");
        assert!(matches!(ty, AxleType::Named { .. }));
    }

    #[test]
    fn test_parse_generic_type() {
        let ty = parse_type_ok("ArrayList<int>");
        match ty {
            AxleType::Named { generic_args, .. } => {
                assert_eq!(generic_args.len(), 1);
            }
            _ => panic!("Expected Named type"),
        }
    }
}
