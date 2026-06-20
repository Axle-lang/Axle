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

> **MÀJ 2026-06-19 — reliquat clôturé.**
> - **U-004** : réduction faite (text 10→3, io 4→2). Les **5 blocs restants**
>   (`text.axle` `bytesToString`/`bufferAddr`/`StringBuilder._reserve`,
>   `io.axle` `asStream`/`streamHandle`) sont des **seams FFI irréductibles**
>   (décay `i8[]→ptr` pour `stringFromBytes`/`libc_memcpy`, bridges `i64↔ptr`
>   pour les `FILE*`). Non supprimables sans un type wrapper langage ; déjà
>   confinés + commentés « seam FFI » + verts au watchdog
>   `check_no_raw_ptr_outside_unsafe.sh`. **Pas d'action — c'est le contrat.**
> - **Axe C** (`Shared<T>` payload non-classe) : limite **documentée** —
>   `docs/memory/tiers/shared-refcount.md` §"Payload shapes" (les deux gardes
>   `unsupported` sur payload non-classe + le rationale).
> - **Perf** (élision OOB sur `T[]` dynamique) : **hors-scope assumé** —
>   soundness-critique (exige une preuve formelle de plage d'induction, jamais
>   une heuristique). Suivi comme follow-up futur dans `remaining.md`.
> - **philosophy.md** documente déjà ce que la surface ne garantit pas
>   (aliasing mutable, cycle-leak hors `Weak`, `ptr` confiné E0707).

---

## U-004 (fin) — Réduire les `unsafe` restants de la stdlib (Axe B)

État actuel des blocs `unsafe` de surface (vérifié 2026-06-15) : `text.axle`
**3**, `io.axle` **2**, `ffi/libc/mem.axle` **0** (`encoding.axle` et
`collections.axle` à 0). La réduction visée est donc largement faite — `text`
est passé de 10 → 3, `io` de 4 → 2, et `mem.axle` n'a plus aucun bloc `unsafe`.

Ces blocs sont **légitimes** (confinés, vérifiés par le watchdog). Le reliquat
réductible : les 3 derniers blocs de `StringBuilder` (`text.axle`) et les 2 de
flux (`io.axle`), à remplacer par des accès `i8[]` bornés comme `encoding.axle`.
La **couture FFI** (`bufferAddr(...) as ptr` aux appels libc) est déjà confinée ;
la consolider derrière une primitive unique `unsafe { slice_from_raw(ptr, len) }`
+ des constructeurs/destructeurs `Buffer` prouvés une fois (Axe D) reste
souhaitable mais n'est plus un éparpillement.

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
