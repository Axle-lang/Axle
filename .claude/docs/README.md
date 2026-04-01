# Axle Compiler — Documentation Technique

> **Ces documents s'adressent aux agents Claude Code.**
> Chaque fichier contient TOUT ce qu'il faut pour implémenter le module correspondant.

---

## Ordre Chronologique d'Implémentation

| # | Fichier | Module | Estimation |
|---|---------|--------|------------|
| 0 | `00-SETUP.md` | Workspace, techno, structure repo | 2-3 jours |
| 1 | `01-LEXER.md` | `axle_lexer` — 80+ tokens, logos | 1-2 semaines |
| 2 | `02-AST.md` | `axle_ast` — Tous les nœuds, visitor | 3-5 jours |
| 3 | `03-PARSER.md` | `axle_parser` — Pratt parser, grammaire | 2-3 semaines |
| 4 | `04-SEMA.md` | `axle_sema` — Types, noms, exceptions | 3-4 semaines |
| 5 | `05-SAFETY.md` | `axle_safety` — Auto-defer, UAF, races | 2-3 mois |
| 6 | `06-CODEGEN.md` | `axle_codegen` — AST → LLVM IR | 3-4 semaines |
| 7 | `07-CONCURRENCY.md` | `axle_runtime` — spawn, Future, channels | 3-4 semaines |
| 8 | `08-STDLIB.md` | `axle_stdlib` — collections, io, http, json | 1.5-2 mois |
| 9 | `09-TOOLING-LSP.md` | `axle_lsp` — LSP, VSCode, JetBrains | 1-1.5 mois |
| 10 | `10-CLI-BUILD.md` | `axle_cli` — CLI, build pipeline, imports | 1-2 semaines |
| 11 | `11-TESTS.md` | Tests E2E, programmes référence, CI | En continu |
| 12 | `12-EXCEPTIONS-CODEGEN.md` | Détail codegen throw/catch, propagation | 2-3 semaines |
| 13 | `13-STRINGS.md` | String runtime, interpolation, codegen | 1-2 semaines |
| 14 | `14-GENERICS.md` | Monomorphisation, inférence, contraintes | 2-3 semaines |
| 15 | `15-ERROR-MESSAGES.md` | Catalogue erreurs, UX développeur | En continu |
| 16 | `16-ANNOTATIONS-REFLECT-FNREF.md` | Annotations runtime, réflexion, références de fonctions | 3-4 semaines |

**Total : 17 documents, ~380 KB de spécification technique.**

---

## Règles pour les Agents Claude Code

1. **Lire le .MD du module AVANT de coder**
2. **Un module = un crate Rust**
3. **Jamais de `panic!()`** — `Result<T, Vec<CompileError>>`
4. **Tests écrits EN MÊME TEMPS que le code**
5. **Suivre l'ordre chronologique**
6. **Ne pas passer au module suivant tant que les critères de validation ne sont pas remplis**

---

## Dépendances

```
00-SETUP
   │
   ├── 01-LEXER ─── 02-AST ─── 03-PARSER
   │                                │
   │                    ┌───────────┤
   │                    │           │
   │                04-SEMA ──── 14-GENERICS
   │                    │
   │                05-SAFETY
   │                    │
   │                06-CODEGEN ─── 12-EXCEPTIONS ─── 13-STRINGS
   │                    │                              │
   │                    ├──────────┬───────────────────┘
   │                    │          │
   │                    ├─ 16-ANNOTATIONS (réflexion, metadata)
   │                    │
   │                07-CONCURRENCY
   │                    │
   │                08-STDLIB
   │                    │
   │               09-TOOLING-LSP
   │
   ├── 10-CLI-BUILD (intègre tout)
   ├── 11-TESTS (en continu)
   └── 15-ERROR-MESSAGES (en continu)
```
