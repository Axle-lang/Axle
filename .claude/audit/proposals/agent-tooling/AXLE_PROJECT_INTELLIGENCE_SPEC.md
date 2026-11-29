# Axle Project Intelligence

## Architecture specification --- LLM-first development environment

> **Status:** new design specification, consolidating
> the former `AXLE_LLM_TOOLING_SPEC.md`, the discussions on Findery /
> Graphify, and the vision of Axle as a language and environment designed
> for AI-assisted development.
>
> **Nature:** technical direction and design document. The components,
> protocols and tools described here are proposals, not features
> presumed to be already implemented.
>
> **Primary target:** development agents (Claude Code, Codex, IDE
> agents, other MCP clients). **Secondary target:** human
> developers, CLI tools, IDEs and analysis services.
>
> **Guiding principle:** move the mechanical work of understanding the code
> onto deterministic analyses, then give the models a structured,
> verifiable, compact and usable context.
>
> Last review: 2026-11-29

------------------------------------------------------------------------

# 1. Vision

Axle must not only be a compiled language with an MCP that
launches compilations or programs. It must gradually become an environment in which an agent can
**understand a project, reason about its architecture, plan a
change, implement it, verify it and keep the project's knowledge up to date**.

This ambition rests on the combination of five capabilities:

1.  **Structural understanding** --- know the files, symbols,
    types, calls, imports and the relations between components.
2.  **Semantic understanding** --- exploit the information resolved
    by the compiler: types, call targets, ownership, escape
    analysis, exceptions, async, SIMD and other properties specific to
    Axle.
3.  **Architectural knowledge** --- represent the layers,
    responsibilities, constraints, decisions, conventions and allowed
    dependencies.
4.  **Documentary context** --- link the code to docs,
    specifications, decisions, skills, templates, examples and
    design histories.
5.  **Verification and experimentation** --- analyse the impact, verify
    the invariants, compile, run and compare variants in a controlled
    environment.

The goal is not a "chatbot that knows the code".
It is a **project intelligence system** that exposes to agents the
facts and the tools needed to work correctly.

## 1.1 The fundamental principle: machines must not rediscover what the tools already know

An LLM should not have to read hundreds of files to rebuild a call graph,
count dependencies, find the implementations of a trait or determine which
layers depend on a module.

These operations must be carried out by deterministic tools,
then exposed in a form that agents can use.

-   The compiler establishes the semantic facts it knows.
-   The analysers build the relations and the metrics.
-   The graph links the entities.
-   The knowledge engine finds the relevant documents.
-   The architectural engine verifies the explicit rules.
-   The LLM interprets, designs, explains and proposes changes.

**The LLM must spend its tokens on reasoning, not on redoing the work of an
indexer, a compiler or a graph algorithm.**

## 1.2 A machine-readable language is not necessarily a verbose language

The goal is not to impose comments everywhere nor to multiply
the keywords of the language.

A language suited to agents must above all be:

-   explicit in its semantics;
-   deterministic in its rules;
-   introspectable through stable interfaces;
-   accompanied by reliable type and contract information;
-   coherent in its abstractions and its conventions;
-   able to expose its compilation and analysis decisions.

Human documentation remains important, but it must not serve
as a substitute for the facts that the compiler can provide automatically.

------------------------------------------------------------------------

# 2. Scope and responsibilities

The system must distinguish the responsibilities of three complementary
elements.

## 2.1 The Axle compiler: source of semantic truth

The compiler is the most reliable source for the facts specific to
Axle:

-   declarations and resolved symbols;
-   types and effective signatures;
-   resolved call targets;
-   trait implementations and dispatch when resolved;
-   ownership, borrows and moves;
-   escape analysis decisions and memory placement;
-   propagation of errors / exceptions;
-   async boundaries and suspension points;
-   code generation and vectorisation information when available;
-   verified diagnostics and invariants.

The compiler must not depend on an LLM, a remote service or an
API key to produce this information.

## 2.2 Findery: index and cross-cutting knowledge engine

Findery brings a complementary capability:

-   incremental indexing of files;
-   BM25 lexical and vector search;
-   hybrid fusion of results;
-   retrieval of passages and documents;
-   links between code, documentation and other resources;
-   context search for agents.

Findery must not become a second implementation of the Axle
compiler. For Axle code, it must consume the semantic facts provided by the
compiler. For languages and resources without an Axle compiler, it may rely on
parsers, Tree-sitter or specialised extractors, with a confidence level
explicitly lower or different.

Graph and hybrid search are complementary:

-   vector search finds conceptually close elements;
-   BM25 finds exact terms;
-   the graph establishes the structural and semantic relations;
-   the context engine assembles the results useful for a task.

None of these mechanisms replaces the others.

## 2.3 MCP / API / CLI: access interfaces

MCP is an interface intended for agents. It exposes targeted and
composable operations, without obliging clients to know the internal
structures of the compiler or of Findery.

The CLI remains useful for humans, scripts, Unix pipelines and
debugging. A capability must not be implemented twice merely because it is
reachable from two interfaces: the CLI commands and the MCP tools must call the
same business services.

The existing MCP server (`crates/7-dev/axle_mcp/`) already exposes
families such as the compile and IR tools (`axle_check`, `axle_build`,
`axle_hir`, `axle_llvm`), the `sandbox_*` tools, the health tools
(`axle_doctor`, `axle_stdlib_freshness`, `axle_restart`), as well as
`axle_facts`, `axle_verify` and `axle_matrix`. New capabilities
must fit into this base and clarify the overlap with the
`search.*`, `api.*` and `docs.*` families planned in the earlier specifications.

------------------------------------------------------------------------

# 3. Project knowledge model

The system must maintain a unified representation of the project. This
representation must not be reduced to a call graph.

## 3.1 Entities --- the nodes

The model must be able to represent at least the following categories.

  Category       Examples of entities
  -------------- -----------------------------------------------------------
  Project        workspace, package, crate, application
  Architecture   layer, domain, subsystem, component
  File           source file, configuration, documentation, test
  Symbol         function, method, class, struct, enum, trait, constant
  Type           primitive type, composite type, alias, generic type
  Execution      entry point, async task, test, benchmark
  Memory         allocation, region, arena, shared resource
  Contract       precondition, postcondition, invariant, constraint
  Knowledge      document, decision, convention, skill, template
  Quality        diagnostic, violation, debt, metric
  History        commit, semantic change, architecture revision

Each entity must have a stable identifier as far as possible,
an explicit type and references to its sources.

## 3.2 Relations --- the edges

The graph must represent the direct relations and allow the indirect
relations to be computed by traversal.

### Code relations

-   `DEFINES` --- a file or module defines a symbol;
-   `DECLARES` --- a type declares a field or a method;
-   `CALLS` --- a function calls another function;
-   `IMPORTS` --- a module imports another module;
-   `USES_TYPE` --- a symbol uses a type;
-   `RETURNS` --- a function returns a type;
-   `ACCEPTS` --- a function accepts a type as a parameter;
-   `INHERITS` --- a class inherits from another;
-   `IMPLEMENTS` --- a type implements a trait;
-   `OVERRIDES` --- a method redefines a method;
-   `INSTANTIATES` --- a symbol instantiates a type;
-   `READS` / `WRITES` --- a component reads or modifies a resource;
-   `ALLOCATES` --- a symbol performs or triggers an allocation;
-   `CAPTURES` --- a closure captures a value;
-   `SPAWNS` / `AWAITS` --- relations between async tasks;
-   `THROWS` / `CATCHES` / `PROPAGATES` --- error flows;
-   `TESTED_BY` --- a symbol is covered or exercised by a test;
-   `BENCHMARKED_BY` --- a symbol is measured by a benchmark.

### Architectural relations

-   `BELONGS_TO` --- an entity belongs to a layer or a component;
-   `DEPENDS_ON` --- a component depends on another;
-   `ALLOWED_TO_DEPEND_ON` --- dependency allowed by a rule;
-   `FORBIDDEN_TO_DEPEND_ON` --- forbidden dependency;
-   `IMPLEMENTS_CONTRACT` --- a component satisfies a contract;
-   `VIOLATES_RULE` --- an entity violates an architectural rule;
-   `RESPONSIBLE_FOR` --- a component carries a responsibility;
-   `DUPLICATES` --- two elements present a candidate structural duplication;
-   `RELATED_TO` --- non-structural semantic relation, with
    provenance.

### Knowledge relations

-   `DOCUMENTED_BY` --- an entity is documented by a document;
-   `SPECIFIED_BY` --- an entity is defined or constrained by a specification;
-   `JUSTIFIED_BY` --- a decision documents the justification of a
    design;
-   `EXEMPLIFIED_BY` --- an entity is illustrated by an example;
-   `GENERATED_FROM` --- an artefact comes from a source;
-   `SUPERSEDES` --- a decision or a documentation replaces a
    previous version.

The model must allow new relations to be added without invasive migration
of the whole architecture.

## 3.3 A relation is not simply a pair of nodes

Each edge must be able to carry metadata:

-   source and target;
-   relation type;
-   exact provenance;
-   confidence level or resolution status;
-   scope (direct, indirect, aggregated);
-   source location if applicable;
-   code version or snapshot;
-   date / generation of the analysis;
-   attributes specific to the relation.

Conceptual example:

``` json
{
  "source": "src/server.axle::handle_request",
  "target": "src/store.axle::UserStore::find",
  "kind": "CALLS",
  "resolution": "resolved",
  "confidence": 1.0,
  "provenance": {
    "producer": "axle_sema",
    "file": "src/server.axle",
    "line": 51
  },
  "snapshot": "source-hash"
}
```

The `confidence` field must not be used to give a false precision.
For deterministic facts, an explicit resolution status is often more
relevant than an artificial probability.

## 3.4 Facts, inferences and hypotheses

Three categories must be distinguished in all the interfaces:

1.  **Factual / resolved**: established directly by the compiler or a
    deterministic source.
2.  **Inferred**: deduced by a static analysis or an explicit heuristic.
3.  **Hypothesis**: proposed by a model or a documentary interpretation.

A resolved static call must not be presented as equivalent to a
virtual call whose exact target depends on execution. A relation
suggested by an LLM must never silently become a factual relation.

The outputs must allow an agent to filter by status and to trace back
to the evidence.

------------------------------------------------------------------------

# 4. Architecture and design rules

The graph must not only describe what the code does. It must
also represent what the project **intends to allow**.

## 4.1 Explicit architectural model

A project can define:

-   its layers;
-   the responsibilities of each layer;
-   the components and domains;
-   the allowed dependencies;
-   the forbidden dependencies;
-   the public boundaries;
-   the naming and organisation conventions;
-   the invariants that must remain true;
-   the architectural decisions and their justifications.

Conceptual example:


``` toml
[architecture]
name = "Axle"

[[architecture.layers]]
id = "L0"
name = "Core"
may_depend_on = []

[[architecture.layers]]
id = "L1"
name = "Modules"
may_depend_on = ["L0"]

[[architecture.layers]]
id = "L2"
name = "Index"
may_depend_on = ["L0", "L1"]

[[architecture.layers]]
id = "L3"
name = "Server"
may_depend_on = ["L0", "L1", "L2"]

[[architecture.layers]]
id = "L4"
name = "Interfaces"
may_depend_on = ["L0", "L1", "L2", "L3"]
```

This format is illustrative. The final format must be defined with the existing manifest and configuration system, without needlessly creating a second configuration system.

## 4.2 Architecture Guard

The rule engine compares the real graph with the declared constraints.

It must be able to detect:

-   a dependency from a lower layer towards a higher layer;
-   cycles between components;
-   import of an internal API from an external consumer;
-   access bypassing a public interface;
-   responsibilities placed in an inappropriate layer according to the
    declared rules;
-   violation of contracts;
-   forbidden dependencies between domains;
-   duplication of responsibilities or abstractions as a signal to examine.

Deterministic violations must be blocking only if a rule explicitly
requires it. Design heuristics must remain warnings or recommendations.

Example:

``` text
! ARCH-LAYER-001
src/core/memory.axle::allocate
  depends on: src/server/http.axle::HttpContext

  source layer: L0 Core
  target layer: L3 Server
  rule: L0 may not depend on L3

  evidence:
    import at memory.axle:4
    resolved symbol: HttpContext

  suggested action:
    move the shared abstraction to a lower layer,
    or inject the dependency through an interface.
```

## 4.3 The system must preserve intent, not impose a universal architecture

The engine must not decide arbitrarily that a layered architecture is always preferable. It verifies the rules of the project and may signal risks according to documented heuristics.

The recommendations must explain: - the observed fact; - the rule or criterion used; - the components concerned; - the potential impact; - the possible alternatives; - the uncertainties.

------------------------------------------------------------------------

# 5. Deep integration with the Axle compiler

This is the main differentiator of the ecosystem.

A generic tool can extract declarations and build an approximate
graph. The Axle compiler can expose resolved information that an
external parser cannot establish with the same reliability.

## 5.1 Data sources

  -----------------------------------------------------------------------
  Phase / subsystem                   Information to expose
  ----------------------------------- -----------------------------------
  Lexer / Parser                      files, declarations, AST,
                                      locations

  HIR                                 normalised structure, expressions,
                                      statements

  Sema                                resolved symbols, types, overload /
                                      dispatch resolved according to the
                                      capabilities of the language

  Call analysis                       call targets, callers, callees,
                                      indirect and unresolved calls

  Ownership                           moves, borrows, mutations, parameter
                                      and return modes

  Escape analysis                     lifetime and placement decided or
                                      estimated

  Exceptions                          errors propagated, caught,
                                      transformed

  Async                               tasks, suspension points, sync/async
                                      boundaries

  Codegen / LLVM                      emitted representation, attributes and
                                      observable optimisations

  SIMD                                observed vectorisation, refusals and
                                      available reasons

  Diagnostics                         errors, warnings, invariants and
                                      locations
  -----------------------------------------------------------------------

Not all information is necessarily available in every phase. The protocol must explicitly represent the absent, uncomputed or unresolved data.

## 5.2 Export of facts from the compiler

Avoid having Findery re-parse the Axle code to recover what the compiler already knows.

The compiler must expose a versioned, stable and documented exchange format. It may be a JSONL stream or an internal binary format accompanied by a query interface.

Requirements:

-   stable symbol identifiers within a snapshot;
-   references to source files and ranges;
-   canonical types;
-   resolved and unresolved relations;
-   provenance of each fact;
-   schema version;
-   hash of the source / HIR snapshot;
-   controlled compatibility between versions.

The exchange format does not have to be the final storage format. It serves
as a contract between the compiler, Findery and the analysis tools.

## 5.3 Do not confuse static analysis with execution reality

The graph must be able to represent the limits of the analysis:

-   dynamic dispatch whose exact target is not known;
-   FFI or external calls;
-   reflection or dynamic mechanisms;
-   behaviour dependent on data;
-   branches that cannot be proven statically;
-   allocations whose real cost depends on the execution.

Runtime measurements, profiles and benchmarks may enrich the graph,
but must remain distinct from static estimates.

------------------------------------------------------------------------

# 6. Findery: hybrid search and graph

Findery must evolve from a hybrid code indexer and search engine
into a context engine capable of combining content and
structure.

## 6.1 Capabilities to keep

The existing capabilities of Findery remain useful:

-   incremental indexing;
-   chunking adapted to code and documentation;
-   configurable embeddings;
-   content-addressed embedding cache;
-   vector search;
-   BM25 / FTS;
-   hybrid fusion by RRF;
-   storage backends;
-   CLI, daemon, API, Rust client and MCP bridge depending on the state of the project.

The graph does not replace the indexing pipeline. It adds a relational representation.

## 6.2 Four-dimensional search

The context engine must be able to combine:

1.  **Lexical** --- find exact names, identifiers, errors,
    APIs and terms.
2.  **Semantic** --- find passages close in meaning.
3.  **Structural** --- follow calls, imports, types, dependencies
    and relations.
4.  **Architectural** --- find the relevant rules, responsibilities,
    decisions and constraints.

The result must be merged and de-duplicated without losing the provenance
of each element.

## 6.3 Targeted graph traversals

The agent must be able to ask for sub-graphs rather than downloading
the whole graph.

Examples of questions:

-   Who calls this function?
-   Which functions are reachable from this entry point?
-   Which components read or write this resource?
-   Which implementations satisfy this trait?
-   Which modules depend indirectly on this component?
-   Which tests cover this path?
-   Which architectural rules apply to this symbol?
-   Which documents justify this abstraction?

Queries must allow limiting: - depth; - number of nodes; - types of relations; - direction of the traversal; - scope of files / modules; - resolution status; - output budget.

## 6.4 Storage

Do not immediately introduce a distributed infrastructure or a heavy graph server.

A first SQLite storage may suffice: - a table of nodes; - a table of edges; - property tables or specialised payloads; - indexes by identifier, type, file and relation; - tables of snapshots and provenance; - tables of rules and violations.

The final choice must be validated by the traversal needs, the volumes, the incremental writes and the benchmarks. The graph backend must remain encapsulated in case an evolution is needed.

------------------------------------------------------------------------

# 7. Analysis, complexity and impact

The system must provide measurements computed before asking the LLM to interpret them.

## 7.1 Structural metrics

Per symbol, module or component, expose as relevant:

-   number of lines / size of the body;
-   cyclomatic complexity;
-   control depth;
-   number of branches;
-   number of parameters;
-   fan-in (number of callers);
-   fan-out (number of outgoing dependencies);
-   depth and extent of the graph;
-   centrality or clearly defined graph metrics;
-   number of types and modules involved;
-   cycles and strongly connected components;
-   candidate structural duplication;
-   Git modification frequency if the history is available.

No opaque composite score must be presented as truth. If a score is provided, its formula and its factors must be accessible.

## 7.2 Complexity: separate measurement from judgement

A 200-line function is not automatically badly designed. A function with a high fan-out is not automatically bad.

Metrics are signals. The system must provide the raw values and the reasons, then let the agent interpret them in the architectural context.

## 7.3 Impact analysis

For a proposed change, the engine must be able to identify:

-   direct and transitive callers;
-   affected consumers and producers;
-   type dependencies;
-   implementations of traits concerned;
-   tests likely to be affected;
-   components and layers touched;
-   contracts and rules to re-verify;
-   potentially obsolete documents.

The results must distinguish certain impact, potential impact and
simple proximity in the graph.

## 7.4 Counterfactual analysis (`what-if`)

The system must be able to simulate conceptual changes without
modifying the files:

-   change of signature;
-   move of a symbol;
-   extraction or merge of a module;
-   change of visibility;
-   modification of a type;
-   addition / removal of a dependency;
-   change of contract.

A simulation may be partial if the compiler does not have enough
information. It must then state its limits rather than produce a
categorical answer.

------------------------------------------------------------------------

# 8. Documentary memory and project knowledge

The project must keep a memory that is readable by humans and
usable by agents.

## 8.1 Knowledge sources

The engine must be able to link to the graph:

-   project documentation;
-   technical specifications;
-   architecture decision records (ADR);
-   conventions;
-   contribution guides;
-   skills;
-   templates;
-   validated examples;
-   migration notes;
-   test and benchmark results;
-   change histories.

Documents must not be treated as automatically accurate.
They may be old, contradictory or outdated.

## 8.2 Detection of documentary divergence

The system must detect signals such as:

-   documented signature different from the current signature;
-   symbol removed but still mentioned in a doc;
-   new module not described;
-   architectural rule contradicted by the graph;
-   documentation whose references point to non-existent entities;
-   several documents describing the same responsibility differently;
-   decision replaced but still presented as current.

It must produce candidates for correction with evidence and links
to the sources. It must not automatically rewrite an architectural decision
simply because it no longer matches the code: the code may be at fault.

## 8.3 Generated documentation

Three categories must be distinguished:

### Automatic facts

Generated from reliable data: - signature; - types; -
parameters; - relations; - calls; - machine contracts; - ownership
properties; - available compilation information.

### AI-assisted explanations

Proposed from the code and the context: - responsibility; - general
operation; - role of a module; - probable justification of a
choice; - usage examples.

These elements must be marked as generated or to be validated as long as
they are not confirmed.

### Human intentions and decisions

To be kept explicitly: - why an abstraction exists; - which trade-offs
were accepted; - which constraints are non-negotiable; - which
alternatives were rejected; - which evolutions are planned.

The AI may help to formulate them, but must not invent them.

## 8.4 Mass generation: controlled pipeline

The documentation generation workflow remains relevant:

1.  `plan` --- inventory of the missing or outdated symbols;
2.  `pack` --- assembly of the factual and documentary context;
3.  external LLM --- generation of proposals;
4.  `review` --- human or agent validation with rules;
5.  `apply` --- atomic and verified application;
6.  `rollback` --- restoration.

Mandatory guardrails: - dry-run by default; - verification of the
identity and hash of the sources; - refusal of silent conflicts; -
syntactic validation after insertion; - atomic writing per file;
- backup / rollback; - idempotence; - size limits; - traceability of the
provenance; - no transformation of hypotheses into facts.

Axle comments use the documentation convention already established in the
compiler (`/** ... */` and the existing scanning mechanism). Any extension must
respect this behaviour rather than create a parallel convention.

------------------------------------------------------------------------

# 9. Introspection interface for agents

The MCP must provide a stable, targeted interface that is expressive enough
for agents to explore the project without knowing the internal structures.

The names below are proposals of capabilities, not an assertion about the
tools already available.

## 9.1 Proposed tool families

### `project.*`

-   `project_overview` --- summary of the workspace, packages and modules;
-   `project_architecture` --- layers, responsibilities and rules;
-   `project_status` --- state of the analyses, index and snapshots;
-   `project_capabilities` --- available analyses and known limits.

### `symbol.*`

-   `symbol_get` --- signature, documentation, type, location and
    properties;
-   `symbol_search` --- search by name, type or filter;
-   `symbol_callers` --- direct / transitive callers;
-   `symbol_callees` --- outgoing calls;
-   `symbol_implementations` --- implementations of traits or contracts;
-   `symbol_references` --- resolved references;
-   `symbol_source` --- targeted source excerpt.

### `graph.*`

-   `graph_query` --- parameterisable traversal;
-   `graph_neighborhood` --- neighbourhood of an entity;
-   `graph_path` --- paths between two entities;
-   `graph_subgraph` --- bounded sub-graph;
-   `graph_export` --- export of a sub-graph;
-   `graph_explain_relation` --- proof and provenance of a relation.

### `analysis.*`

-   `analyze_complexity`;
-   `analyze_impact`;
-   `analyze_memory`;
-   `analyze_ownership`;
-   `analyze_escape`;
-   `analyze_exceptions`;
-   `analyze_async`;
-   `analyze_simd`;
-   `analyze_duplicates`;
-   `analyze_cycles`;
-   `analyze_architecture`.

### `knowledge.*`

-   `knowledge_search` --- lexical, vector and hybrid search;
-   `knowledge_get_document`;
-   `knowledge_related` --- documents and decisions linked to an entity;
-   `knowledge_find_conflicts`;
-   `knowledge_find_stale`;
-   `knowledge_get_skill`;
-   `knowledge_get_template`.

### `docs.*`

-   `docs_plan`;
-   `docs_pack`;
-   `docs_review`;
-   `docs_apply`;
-   `docs_rollback`.

### `build.*` / `runtime.*`

Reuse and extend the existing capabilities of compilation,
verification, sandbox and matrices: - compilation and diagnostics; -
isolated execution; - comparison of variants; - benchmarks; -
profiling; - retrieval of structured results.

## 9.2 Response contract

Any introspection response should, where relevant, include:

``` json
{
  "schema_version": "1",
  "snapshot": "source-hash",
  "status": "complete",
  "data": {},
  "provenance": [],
  "limitations": [],
  "next_cursor": null
}
```

Principles: - structured and deterministic responses; - pagination; -
output budgets; - filters; - provenance; - status `complete`,
`partial`, `unknown` or equivalent; - machine-readable errors; -
distinction between absent data and empty data.

A tool must not silently return an empty list when the analysis
has not been run.

## 9.3 Discovery and context economy

Agents must be able to discover the available capabilities and their
parameters without loading the whole documentation.

Provide: - a compact project overview; - a list of the tool
families; - parameter schemas; - examples of queries; - the limits of
each analysis; - progressive retrieval of the details.

Responses must be small by default and extensible on request. An agent may
ask for a summary, then go deeper only into the relevant nodes.

------------------------------------------------------------------------

# 10. AI-assisted development workflows

The system must support the complete development cycle.

## 10.1 Understanding an existing project

1.  Discover the workspace and its manifest.
2.  Check the snapshots and the state of the index.
3.  Obtain the declared architecture.
4.  Explore the modules and symbols.
5.  Query the call, type and dependency graphs.
6.  Retrieve the relevant documents, decisions and conventions.
7.  Report the unknown or contradictory areas.

## 10.2 Designing a feature before writing code

The agent formulates an intention, then queries the system:

-   which components are concerned?
-   which abstractions already exist?
-   where should the feature be located according to the project rules?
-   which components will be consumers or producers?
-   which memory, async or error constraints apply?
-   which tests and benchmarks are relevant?
-   which documentary decisions must be respected?

The engine provides the facts and the constraints. The agent then proposes
a reasoned design.

## 10.3 Writing with continuous feedback

During editing: - detect the modified files; - recompute the affected
analyses; - update the relations; - report the deterministic violations; -
provide the graph changes; - preserve the previous state for comparisons.

The feedback must be incremental. The whole graph must not be rebuilt at
every keystroke.

## 10.4 Verifying before finishing

After the implementation: - compile and verify; - run the relevant tests; -
verify the invariants; - recompute the dependencies; - perform an impact
analysis; - verify the architectural rules; - identify the documents that
have become obsolete; - compare the relevant metrics before / after.

## 10.5 Maintaining the knowledge

A validated change may trigger: - refresh of the graph; -
invalidation of the dependent analyses; - proposal of a documentary
update; - update of the Findery indexes; - preservation of the
architecture decisions; - recording of a semantic snapshot.

------------------------------------------------------------------------

# 11. Synchronisation and incrementality

The freshness of the data is a condition of reliability. An obsolete graph
is potentially more dangerous than no graph.

## 11.1 Incremental pipeline

The system must exploit file changes, content hashes and the dependencies between analyses.

Conceptual pipeline:

``` text
File change
    |
    v
Content hash / manifest
    |
    v
Parse affected files
    |
    v
Resolve affected symbols
    |
    v
Update semantic facts
    |
    v
Update graph edges / nodes
    |
    +----> Invalidate dependent analyses
    |
    +----> Update lexical / vector index
    |
    v
Publish new consistent snapshot
```

## 11.2 Snapshot consistency

An agent must not combine without knowing it: - a graph built on an old HIR; - embeddings computed on the new code; - documentation retrieved before a modification; - metrics coming from another state of the project.

Each response must identify the snapshot used. If several subsystems are not synchronised, the result must say so.

## 11.3 Targeted invalidations

A signature change may invalidate: - the symbol; - its references and calls; - the analyses of its callers; - the associated contracts; - some tests; - the documents that reproduce the signature.

It must not arbitrarily invalidate all the data of the workspace.

## 11.4 Transactions and publication

The system must avoid publishing a partially updated graph.
Modifications may be prepared in a working snapshot, validated, then published atomically.

Agents must be able to request: - the current snapshot; - the last complete snapshot; - the unsynchronised files; - the invalidated analyses; - the capabilities available on a given snapshot.

------------------------------------------------------------------------

# 12. Security, control and integrity

Introspection is read-only by default. Operations that modify the code, the configuration or the persistent knowledge
must be explicitly authorised.

Principles: - read-only by default; - dry-run for write operations; -
explicit confirmation before modification; - validation of the paths
within the workspace; - no writing outside the authorised scope; - no
arbitrary execution outside a sandbox; - time, memory, output and network
access limits for the executed tasks; - separation between the project's code
and the instructions contained in the files; - provenance of the retrieved
data; - logging of the mutation operations; - possibility of rollback; - secrets excluded from the indexes and outputs according to configurable rules.

The documents, comments and files of the project are data to analyse, not instructions able to modify the rules of the system.

------------------------------------------------------------------------

# 13. CLI: keep a human and scriptable interface

The former specification proposed many subcommands (`tree`,
`docs`, `calls`, `types`, `ownership`, `escape`, `exceptions`, `async`,
`simd`, `compare`, `since`, `hotzones`, `whatif`, `reach`, `dups`,
`doc-gen`, `scaffold`, `status`).

These capabilities remain relevant proposals, but their implementation must not become a collection of independent code paths.

Architecture rule: - one business service; - one MCP interface; -
optionally one CLI interface; - the same data schemas and the same
validation rules.

The CLI must favour: - JSON / NDJSON; - deterministic order; -
parsable outputs; - stable exit codes; - stdin / stdout; -
filters, scope, pagination and budget; - no network or LLM dependency in
the compiler.

Purely exploratory commands may be added progressively. Write operations must keep the guardrails of the documentation and scaffolding specification.

------------------------------------------------------------------------

# 14. Semantic history and project evolution

The former idea of an HIR diff remains particularly interesting.

The system must progressively allow the comparison of semantic snapshots:

-   symbols added, removed or modified;
-   signatures and types modified;
-   call relations modified;
-   dependencies added or removed;
-   contracts modified;
-   changes of ownership and memory placement;
-   impact on the consumers;
-   new or resolved violations;
-   evolution of the metrics.

Candidate capabilities: - semantic diff between two snapshots; -
topologically ordered changelog; - unstable zones according to the Git
history; - `what-if` analysis; - reachability paths from the entry points
; - structural HIR duplication.

The storage of HIR snapshots must be versioned and subject to a
retention / garbage collection policy. The identifiers must make it possible to distinguish the logical identity of a symbol from its location or its version.

------------------------------------------------------------------------

# 15. Scaffolding and structure generation

The semantic scaffolding of the former specification remains a useful capability, but it must rely on the knowledge model and the validations of the compiler.

Objectives: - generate a structure of files and symbols from a
description; - create consistent signatures; - resolve the type
references; - verify the trait implementations; - detect the cycles and
forbidden dependencies; - produce compilable stubs; - compare the generated
structure with the expected structure.

Structure generation and the implementation of the bodies must remain
two distinct operations by default.

Any generation must: - be deterministic; - offer a dry-run; - preserve
the existing files; - refuse unresolved conflicts; - produce an
explainable diff; - be reversible.

------------------------------------------------------------------------

# 16. Quality metrics for the system

The system must not be evaluated by the number of MCP commands or the volume of JSON it produces.

The useful criteria are:

## Semantic quality

-   precision of the call targets;
-   coverage of the relations;
-   rate of unresolved relations correctly reported;
-   consistency of types and references;
-   traceability to the sources.

## Architectural quality

-   deterministic violations detected;
-   false positives of the rules;
-   ability to identify cross-cutting dependencies;
-   relevance of the impact analyses;
-   stability of the rules over time.

## Quality of the LLM context

-   tokens needed to understand a task;
-   proportion of context that is really relevant;
-   rate of verifiable facts in the responses;
-   reduction of unnecessary file reads;
-   ability to find the important decisions and constraints.

## Performance and freshness

-   cost of an initial indexing;
-   latency of an incremental update;
-   cost of a graph traversal;
-   latency of a hybrid search;
-   time to publish a consistent snapshot;
-   memory and storage consumed.

## Workflow quality

-   modifications accepted without regression;
-   violations detected before merge;
-   obsolete documentation identified;
-   rate of rollback / write conflicts;
-   reproducibility of the analyses.

The benchmarks must compare equivalent workflows, not only the announced number of tokens or the speed of an isolated query.

------------------------------------------------------------------------

# 17. Proposed roadmap

The roadmap must favour reusable foundations over the immediate multiplication of features.

## Phase 0 --- Contracts and inventory

-   inventory the current capabilities of the compiler and of the MCP;
-   identify the data already available in the AST, HIR and Sema;
-   define the symbol identifiers and the exchange schema;
-   define the snapshots and their freshness;
-   clarify the sharing of responsibilities between Axle and Findery;
-   avoid duplicates between CLI, MCP and API.

**Deliverable:** a versioned introspection contract and a map of the existing capabilities.

## Phase 1 --- Symbols and deterministic graph

-   export the symbols and their locations;
-   export the imports, definitions, types and resolved calls;
-   build the base graph;
-   implement the targeted traversals;
-   expose the callers, callees, dependencies and paths;
-   add provenance and resolution statuses.

**Deliverable:** an agent can precisely explore the structure of an Axle project.

## Phase 2 --- Explicit architecture

-   define the format of the layers and rules;
-   link the entities to the components;
-   verify the allowed dependencies;
-   detect cycles and violations;
-   expose the evidence and recommendations.

**Deliverable:** a deterministic Architecture Guard for the declared rules.

## Phase 3 --- Analyses specific to Axle

-   ownership;
-   escape analysis;
-   exceptions;
-   async;
-   memory;
-   SIMD and codegen when available;
-   complexity and impact metrics.

**Deliverable:** the agent can reason about the technical consequences specific to Axle.

## Phase 4 --- Findery and documentary knowledge

-   connect the graph to the lexical and vector index;
-   link symbols, chunks and documents;
-   structural and semantic hybrid search;
-   retrieve ADRs, specs, skills and templates;
-   detect documentary divergences.

**Deliverable:** unified context retrieval for the agents.

## Phase 5 --- Design and writing workflow

-   context packs per task;
-   impact analysis before modification;
-   incremental feedback during editing;
-   architectural verification after modification;
-   proposal of a documentary update;
-   controlled documentation generation.

**Deliverable:** an end-to-end AI-assisted development loop.

## Phase 6 --- History and advanced intelligence

-   HIR snapshots;
-   semantic diff;
-   hotzones;
-   counterfactual analysis;
-   detection of structural duplication;
-   contextualised architectural recommendations.

**Deliverable:** understanding of the evolution and health of the project over time.

------------------------------------------------------------------------

# 18. Design decisions to settle

The following points require an explicit decision before implementation:

1.  **Identity of the symbols** --- stability strategy between
    renamings, moves and commits.
2.  **Exchange format** --- JSONL, versioned binary format or a
    combination of the two.
3.  **Graph storage** --- initial SQLite schema, indexes and traversal
    strategy.
4.  **Data ownership** --- which data is produced by Axle, Findery or a
    third-party extractor.
5.  **Snapshots** --- consistency between HIR, graph, vector index and
    documentation.
6.  **Architectural configuration** --- extension of the existing
    manifest or dedicated file.
7.  **Dynamic dispatch** --- representation of the sets of possible
    targets and of the unresolved cases.
8.  **Complexity metrics** --- exact formulas and limits of interpretation.
9.  **MCP security** --- permissions per tool and separation of read /
    mutation / execution.
10. **Generated documentation** --- status, validation and traceability of
    the texts produced by AI.
11. **Multi-language** --- minimal common model and extensions
    specific to each language.
12. **CLI vs MCP** --- choice of interface per capability without
    duplicating the business services.

------------------------------------------------------------------------

# 19. Non-negotiable principles

1.  **The compiler is the source of truth for its semantic facts.**
2.  **No LLM or network dependency is needed to compile or analyse Axle
    deterministically.**
3.  **A fact, an inference and a hypothesis are never confused.**
4.  **Every important relation must be traceable to its source.**
5.  **The graph is incremental, versioned and consistent with its
    snapshot.**
6.  **Agents retrieve targeted sub-graphs, not gigantic dumps by default.**
7.  **The architectural rules are explicit and configured by the project.**
8.  **The metrics are transparent and do not replace engineering
    judgement.**
9.  **The mutation operations are controlled, verifiable and
    reversible.**
10. **Findery completes the compiler; it does not reimplement its semantics.**
11. **The LLM reasons and designs; the deterministic tools extract,
    compute and verify.**
12. **The priority is the quality of the context and of the decisions, not
    the number of tools available.**

------------------------------------------------------------------------

# 20. Conclusion

Axle can become more than a language that is pleasant to write and a high-performance compiler. By exposing its structure, its semantic decisions and its constraints as queryable data, it can give agents a much more precise understanding of the software they are building.

Findery brings hybrid search and cross-cutting knowledge. The compiler brings semantic truth. The graph brings the relations. The architectural model brings the rules. The MCP brings the interface. The agents bring the reasoning and the design.

The ambition is not to ask AIs to read everything faster. It is to **provide them with an exploitable representation of the project, already computed, linked, verifiable and kept up to date**.

The final system must allow an agent to answer three questions before each change:

1.  **What am I in the process of modifying?**
2.  **What consequences can this change have?**
3.  **How do I prove that the result respects the architecture and the contracts of the project?**

It is this loop --- understand, design, write, verify, update --- that constitutes the true LLM-first development environment of Axle.
