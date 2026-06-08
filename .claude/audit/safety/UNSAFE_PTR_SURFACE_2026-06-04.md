# Audit surface `unsafe` / `ptr<T>` — reliquat

> Le verdict d'origine (« NON : `unsafe` cosmétique, write arbitraire trivial,
> sûreté temporelle absente ») est **levé**. Le chemin critique 1→2→3→7 est
> landé :
>
> - **U-001 fermé** — `unsafe { }` est un vrai marqueur : `StatementKind::Unsafe`
>   (AST), `FunctionCtx::unsafe_depth` / `with_unsafe` / `in_unsafe`
>   (`hir_builder/ctx/lower_ctx.rs`). Le parser ne réduit plus à un bloc nu.
> - **U-002 fermé** — deref de `ptr<T>` (`expr/access_grp/pointer_ops.rs`) et
>   casts `i64↔ptr` (`expr/coerce/type_ops.rs`) refusés hors `unsafe` avec
>   **E0707** ; 8 samples `compile_fail/unsafe/*`.
> - **U-003 fermé (payload classe)** — `emit_share_owned` / `emit_try_unwrap`
>   émettent de l'IR réel (`alloc/transitions.rs` : `shared_alloc` + memcpy +
>   diamant `refcount_dec == 1`) ; samples `shared_wrap_try_unwrap.axle`,
>   `try_unwrap_loop_no_double_free.axle`.
> - **U-005/U-006 fermés** par l'autre chantier mémoire : borrow-escape **E0513**
>   (`hir_checks/ownership/borrow_escape.rs`), `noalias` prouvé-ou-omis
>   (`optimization/attrs/param_attrs/aliasing.rs`), teardown tier-aware, `Weak<T>`.
> - **Watchdog** `tools/check_no_raw_ptr_outside_unsafe.sh` en place et vert.
> - `encoding.axle` migré en `i8[]` borné : **0 `unsafe`** (preuve de concept Axe B).
>
> Ne reste que la **réduction de surface** (soustractif, hygiène/perf — plus un
> trou de sûreté) ci-dessous.

---

## U-004 (fin) — Réduire les `unsafe` restants de la stdlib (Axe B)

État actuel des blocs `unsafe` de surface : `text.axle` **10**, `io.axle` **4**,
`ffi/libc/mem.axle` **1** (`encoding.axle` et `collections.axle` à 0).

Ces blocs sont désormais **légitimes** (confinés, vérifiés par le watchdog), mais
une partie reste réductible : remplacer les manipulations de buffer par
pointeur brut dans `StringBuilder` (`text.axle`) et les flux (`io.axle`) par des
accès `i8[]` bornés, comme déjà fait pour `encoding.axle`. Ce qui restera après
est la **couture FFI irréductible** (`mem.axle`, `bufferAddr(...) as ptr` aux
appels libc) — à confiner derrière une primitive unique
`unsafe { slice_from_raw(ptr, len) }` + des constructeurs/destructeurs `Buffer`
prouvés une fois (Axe D), plutôt qu'éparpillée.

## Axe C — `Shared<T>` pour payload non-classe (buffers co-possédés)

`emit_share_owned` / `emit_try_unwrap` ne gèrent que les **payloads classe** (deux
gardes `unsupported("… requires a class payload type")` dans `transitions.rs`).
Un `Shared<i8[]>` (buffer partagé qui traverse un `spawn` / stocké long-terme)
n'est donc pas émis. À étendre si la co-possession de buffers plats est requise ;
sinon, documenter la limite (un buffer non-échappant reste un `i8[]` emprunté
gratuit — c'est le cas commun).

## Perf — élision des bounds-checks sur `T[]` dynamique (Axe B, action 4)

La garde OOB dynamique existe (`mem/index/gep.rs`). Pour que la migration
`Buffer` ne coûte pas en perf vs le pointeur brut, étendre l'**élision** de la
garde aux `T[]` dynamiques sur index prouvé (plage d'induction `for i of
0..buf.length`), comme déjà fait pour `T[N]` statique. **Soundness-critique** :
gater par preuve formelle de plage, jamais par heuristique — un faux positif =
OOB.

---

## Tripwires à maintenir

- Un deref `*p` / un cast `i64↔ptr` hors `unsafe` **doit** échouer (`E0707`).
- `grep -rn "as ptr" crates/*/axle` ne doit renvoyer que des sites sous `unsafe`
  (watchdog `check_no_raw_ptr_outside_unsafe.sh`).
- `philosophy.md` documente explicitement ce que la surface **ne** garantit pas
  (aliasing mutable, cycle-leak hors `Weak`) — franchise à conserver.
