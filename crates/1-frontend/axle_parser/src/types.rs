use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{AxleType, GenericParam, TypePattern};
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
        prim::U8 => AxleType::U8,
        prim::U16 => AxleType::U16,
        prim::U32 => AxleType::U32,
        prim::U64 => AxleType::U64,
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

/// Stamp the `dyn` trait-object marker onto a freshly parsed `Named` base
/// type. The caller guarantees the type is a `Named` (`dyn` over any other
/// shape is rejected with `ERR_DYN_ON_PRIMITIVE`); a non-`Named` here is a
/// caller bug, returned unchanged rather than panicking.
fn mark_dyn(ty: AxleType) -> AxleType {
    match ty {
        AxleType::Named {
            name,
            generic_args,
            is_dyn: _,
        } => AxleType::Named {
            name,
            generic_args,
            is_dyn: true,
        },
        other => other,
    }
}

impl Parser {
    /// Parse type annotation (with suffixes like [] and | null). The public
    /// entry bounds recursion depth ([`with_depth`]) so a deeply-nested generic
    /// (`Vec<Vec<Vec<…>>>`) returns a `ParseError` rather than overflowing.
    pub fn parse_type(&mut self) -> Result<AxleType, ParseError> {
        self.with_depth(|p| p.parse_type_inner())
    }

    fn parse_type_inner(&mut self) -> Result<AxleType, ParseError> {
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
        // `dyn Trait` — the explicit trait-object marker. A trait-typed
        // value dispatches dynamically off the RTTI header (a trait lowers
        // to the shared trait contract), so `dyn` resolves to the named
        // trait type; the dispatch and conformance machinery is reused
        // unchanged. The marker rides on the resulting `Named`'s `is_dyn`
        // flag so a later fat-pointer lowering can distinguish `dyn Trait`
        // from a bare trait name.
        //
        // `dyn` applies only to a trait, which always surfaces as a `Named`.
        // A repeated `dyn dyn` is rejected up front; every other non-trait
        // shape — a primitive, a SIMD-sugar identifier (`i32x4`), an array,
        // a tuple — is caught by requiring the parsed base to be `Named`, so
        // the marker can never be silently dropped onto a type that cannot
        // carry it.
        if self.check(&Token::Dyn) {
            self.advance();
            if self.check(&Token::Dyn) {
                return Err(self.error(crate::messages::ERR_DYN_REPEATED));
            }
            let base = self.parse_base_type()?;
            return match base {
                AxleType::Named { .. } => Ok(mark_dyn(base)),
                _ => Err(self.error(crate::messages::ERR_DYN_ON_PRIMITIVE)),
            };
        }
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
            Token::TypeU8 => {
                self.advance();
                Ok(AxleType::U8)
            }
            Token::TypeU16 => {
                self.advance();
                Ok(AxleType::U16)
            }
            Token::TypeU32 => {
                self.advance();
                Ok(AxleType::U32)
            }
            Token::TypeU64 => {
                self.advance();
                Ok(AxleType::U64)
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
                    self.expect_generic_close()?;
                    Ok(AxleType::Pointer(Some(Box::new(inner))))
                } else {
                    Ok(AxleType::Pointer(None))
                }
            }
            // `extern "C" (T1, T2) => R` — a thin C function pointer. The
            // marker is the same one a declaration carries, in front of the
            // type form the language already has: one word, and the position
            // says what it governs. Anything else after the marker in type
            // position is a mistake worth naming rather than a tuple.
            Token::Extern => {
                let abi = self.parse_extern_marker()?;
                let ty = self.parse_base_type()?;
                let AxleType::Function {
                    params,
                    return_type,
                    is_async,
                    is_variadic,
                    ..
                } = ty
                else {
                    return Err(self.error_hint(
                        crate::messages::ERR_EXTERN_TYPE_NOT_A_FUNCTION,
                        crate::messages::HINT_EXTERN_TYPE_NOT_A_FUNCTION,
                    ));
                };
                Ok(AxleType::Function {
                    params,
                    return_type,
                    is_async,
                    is_variadic,
                    abi,
                })
            }
            Token::LParen => {
                // A parenthesised type list is either a tuple `(i32, f64)`
                // or the parameter list of a function type when a `=>`
                // return arrow follows: `(i32, i32) => i32`, `() => void`.
                self.advance();
                let mut types = Vec::new();
                if !self.check(&Token::RParen) {
                    types.push(self.parse_type()?);
                    while self.match_token(&Token::Comma) {
                        types.push(self.parse_type()?);
                    }
                }
                self.expect(Token::RParen)?;
                if self.match_token(&Token::FatArrow) {
                    let return_type = self.parse_type()?;
                    return Ok(AxleType::Function {
                        params: types,
                        return_type: Box::new(return_type),
                        is_async: false,
                        is_variadic: false,
                        abi: None,
                    });
                }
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
                Ok(AxleType::Named {
                    name,
                    generic_args,
                    is_dyn: false,
                })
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
        self.expect_generic_close()?;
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
                self.parse_bound_list()?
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
        self.expect_generic_close()?;
        Ok(params)
    }

    /// Parse a type-level pattern — the left side of an `impl Self`
    /// branch or a `match type` arm: `_`, `_ where Self: A + B`, or an
    /// exact / constructor type (`i32`, `Vec<E>`, `HashMap<K, V>`).
    ///
    /// `_` is lexed as an identifier, so it is matched here before
    /// falling through to [`Parser::parse_type`] (which would otherwise
    /// read it as a `Named` type).
    pub(crate) fn parse_type_pattern(&mut self) -> Result<TypePattern, ParseError> {
        if matches!(self.peek(), Token::Identifier(s) if s == "_") {
            self.advance();
            // Optional blanket guard: `_ where Self: A + B`.
            if matches!(self.peek(), Token::Identifier(s) if s == "where") {
                self.advance();
                let kw = self.expect_identifier()?;
                if kw != "Self" {
                    return Err(self.error(crate::messages::ERR_EXPECTED_SELF_IN_WHERE_GUARD));
                }
                self.expect(Token::Colon)?;
                let mut bounds = vec![self.parse_type()?];
                while self.match_token(&Token::Plus) {
                    bounds.push(self.parse_type()?);
                }
                return Ok(TypePattern::WildcardWhere(bounds));
            }
            return Ok(TypePattern::Wildcard);
        }
        // A single type, or a `|`-separated alternation `i8 | i16 | i32`.
        // `parse_type` consumes `T | null` as one nullable but leaves a
        // `|` before any other type for us, so the loop collects the rest.
        let first = self.parse_type()?;
        if !self.check(&Token::Pipe) {
            return Ok(TypePattern::Type(first));
        }
        let mut types = vec![first];
        while self.match_token(&Token::Pipe) {
            types.push(self.parse_type()?);
        }
        Ok(TypePattern::AnyOf(types))
    }

    /// Parse a `+`-separated trait-bound list: `A`, or `A + B + C`.
    ///
    /// Bounds are joined with `+` (not `,`) so the comma stays free to
    /// separate generic parameters — `<T: A + B, U: C>` parses `T: A+B`
    /// and `U: C` unambiguously. Each bound is a trait name resolved by
    /// sema's bound-verification pass; here they are captured as raw
    /// spellings on `GenericParam::constraints`.
    pub fn parse_bound_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut bounds = vec![self.parse_bound()?];
        while self.match_token(&Token::Plus) {
            bounds.push(self.parse_bound()?);
        }
        Ok(bounds)
    }

    /// Parse one trait bound: a trait name, optionally with type arguments
    /// (`Iterable<E>`). The arguments are consumed so the bound list does
    /// not stop at the `<`; only the trait's base name is retained, since
    /// `GenericParam::constraints` (a `Vec<String>`) carries trait names, not
    /// their type arguments.
    fn parse_bound(&mut self) -> Result<String, ParseError> {
        let name = self.expect_identifier()?;
        let _dropped_args = self.maybe_parse_type_args()?;
        Ok(name)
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

    /// A nested generic closes the inner and outer `>` with one lexed `>>`
    /// token; `expect_generic_close` splits it so both levels parse.
    #[test]
    fn test_parse_nested_generic_splits_double_close() {
        let ty = parse_type_ok("ArrayList<Shared<Point>>");
        let AxleType::Named {
            name, generic_args, ..
        } = ty
        else {
            panic!("expected outer Named");
        };
        assert_eq!(name, "ArrayList");
        assert_eq!(generic_args.len(), 1);
        let AxleType::Named {
            name: inner_name,
            generic_args: inner_args,
            ..
        } = &generic_args[0]
        else {
            panic!("expected inner Named");
        };
        assert_eq!(inner_name, "Shared");
        assert_eq!(inner_args.len(), 1);
    }

    /// Triple nesting closes with a single lexed `>>>` token, split twice.
    #[test]
    fn test_parse_triple_nested_generic_splits_triple_close() {
        let ty = parse_type_ok("A<B<C<i32>>>");
        let AxleType::Named { generic_args, .. } = ty else {
            panic!("expected Named");
        };
        // One arg at each level — proves all three closes were consumed.
        assert_eq!(generic_args.len(), 1);
        let AxleType::Named {
            generic_args: b, ..
        } = &generic_args[0]
        else {
            panic!("expected level-2 Named");
        };
        assert_eq!(b.len(), 1);
        assert!(matches!(&b[0], AxleType::Named { .. }));
    }

    /// A second generic dimension also nests: `HashMap<i32, ArrayList<i32>>`
    /// closes the inner `ArrayList<i32>` and the outer `HashMap<…>` from one
    /// `>>`.
    #[test]
    fn test_parse_two_dim_generic_with_nested_arg() {
        let ty = parse_type_ok("HashMap<i32, ArrayList<i32>>");
        let AxleType::Named { generic_args, .. } = ty else {
            panic!("expected Named");
        };
        assert_eq!(generic_args.len(), 2);
        assert!(matches!(&generic_args[1], AxleType::Named { .. }));
    }

    /// The typed-pointer close `ptr<ptr<i32>>` is the same fused `>>`.
    #[test]
    fn test_parse_nested_typed_pointer() {
        let ty = parse_type_ok("ptr<ptr<i32>>");
        let AxleType::Pointer(Some(inner)) = ty else {
            panic!("expected typed pointer");
        };
        assert!(matches!(*inner, AxleType::Pointer(Some(_))));
    }

    #[test]
    fn test_parse_generic_params_multi_bound_plus_separated() {
        let tokens = tokenize("<T: A + B, U: C>").expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        let params = parser.maybe_parse_generic_params().expect("Parse failed");
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].name, "T");
        assert_eq!(
            params[0].constraints,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(params[1].name, "U");
        assert_eq!(params[1].constraints, vec!["C".to_string()]);
    }

    #[test]
    fn test_parse_generic_params_no_bounds() {
        let tokens = tokenize("<T, U>").expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        let params = parser.maybe_parse_generic_params().expect("Parse failed");
        assert_eq!(params.len(), 2);
        assert!(params[0].constraints.is_empty());
    }

    #[test]
    fn test_parse_generic_params_bound_with_type_args_keeps_base_name() {
        // `<T: Iterable<E>, U>` must not stop at the bound's `<`; its type
        // arguments are consumed and dropped, the base name retained.
        let tokens = tokenize("<T: Iterable<E>, U>").expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        let params = parser.maybe_parse_generic_params().expect("Parse failed");
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].constraints, vec!["Iterable".to_string()]);
        assert!(params[1].constraints.is_empty());
    }

    /// A bound whose `>` is immediately followed by the enclosing `>` —
    /// `<T: Iterable<E>>` — lexes the two closes as one `>>`;
    /// `expect_generic_close` splits it so both the bound's type args and
    /// the generic-param list close.
    #[test]
    fn test_parse_generic_params_bound_with_nested_type_args_close() {
        let tokens = tokenize("<T: Iterable<E>>").expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        let params = parser.maybe_parse_generic_params().expect("Parse failed");
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].constraints, vec!["Iterable".to_string()]);
    }

    #[test]
    fn test_parse_dyn_trait_resolves_to_named() {
        let ty = parse_type_ok("dyn Drawable");
        assert!(
            matches!(ty, AxleType::Named { ref name, is_dyn, .. } if name == "Drawable" && is_dyn)
        );
    }

    #[test]
    fn test_parse_bare_trait_is_not_dyn() {
        let ty = parse_type_ok("Drawable");
        assert!(
            matches!(ty, AxleType::Named { ref name, is_dyn, .. } if name == "Drawable" && !is_dyn)
        );
    }

    fn parse_type_err(source: &str) -> ParseError {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser.parse_type().expect_err("expected a parse error")
    }

    #[test]
    fn test_parse_dyn_repeated_is_error() {
        let _ = parse_type_err("dyn dyn Drawable");
    }

    #[test]
    fn test_parse_dyn_on_primitive_is_error() {
        let _ = parse_type_err("dyn i32");
    }
}
