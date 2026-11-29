# `agent-tooling/` — a compiler an agent can query

> **The server exists; these three documents say what it still has to become.** The repository
> already serves agents through `crates/7-dev/axle_mcp` (catalogue published by `tools::list_json`).
> The three specs below overlap, and **no decision has settled which one governs**. Reading them
> out of order gets a capability built in two places.

> Last review: 2026-11-29

## The plans

| File | Subject | Status |
|---|---|---|
| [`AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) | the **remainder** of the MCP server spec (axioms, families not built) | the server exists; A3 (toolchain honesty) and A4 (ceiling, timeout, sandbox) are built; A2 (deterministic fingerprint) and what depends on it are not |
| [`AXLE_LLM_TOOLING_SPEC.md`](AXLE_LLM_TOOLING_SPEC.md) | `axle` semantic-analysis subcommands for agents (`ownership`, `escape`, `exceptions`, `simd`…) | draft; **no command exists**; the server already serves, for a single source, the counterparts of `axle_own`, `axle_why`, `axle_facts` |
| [`AXLE_PROJECT_INTELLIGENCE_SPEC.md`](AXLE_PROJECT_INTELLIGENCE_SPEC.md) | the full LLM-first environment: project graph, index (Findery), architecture guard, documentary memory, tool families | a direction proposal; **declares itself the consolidator** of the previous spec |

## Who covers what

| Capability | MCP (server spec) | Subcommand (LLM spec) | Project intelligence |
|---|---|---|---|
| compile, verify, run, compare | built | — | "reuse and extend" |
| compiler decisions (`why`, `own`, `facts`) | built, **one source** | proposed, view per project | `analysis.*` |
| **per-project** and per-signature view | not | proposed (`--summary`, `--from main`) | `project.*`, `symbol.*`, `graph.*` |
| search, API, docs, idioms | not built | proposed | `knowledge.*`, `docs.*` |
| memory / CPU of a program | **no** | no | cites `analyze_memory` and `runtime.profiling` without designing them → [`../resource-audit/`](../resource-audit/README.md) |
| architecture guard, impact, what-if | no | no | proposed |

The project-intelligence spec is the broadest; it says itself that it consolidates the LLM spec. If that holds, the LLM spec becomes an appendix (its commands, its formats) and must no longer be taken up alone.

## The question that comes first

*Is this family a subcommand of `axle` or an MCP tool?* It is a product decision: it goes into [`../../decisions/README.md`](../../decisions/README.md) the day it is taken. The ledger carries it as `§234`, with the proposal `§X1` (one tool registry, two façades, one projection of the same function `Query -> Report`).

## Reading order

**This page → the server spec (what remains) → project intelligence (the direction) → the LLM spec (the commands)**, keeping in mind that the last two overlap.
