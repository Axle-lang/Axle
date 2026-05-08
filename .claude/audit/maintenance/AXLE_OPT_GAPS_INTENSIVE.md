# Listing exhaustif des optimisations manquantes — `intensive.axle`

> Source : `tests/debug/intensive.axle` (113 L, 7 boucles principales sur arrays
> de 10M / 2.5M éléments).
> IR comparées : `tests/debug/intensive_O0.ll` (462 L) vs
> `tests/debug/intensive_O2.ll` (511 L après unroll LLVM × 4).
> Date : 2026-05-09. Branche `dev` @ tag `v0.1.46`.

Le code est divisé en sept blocs (A → G) :

  - **A** Sieve d'Eratosthène 10M (boolean[10M] + memset zéro + double `while`)
  - **B** Remplissage `bigArr : i32[10M]` via LCG + abs‑modulo
  - **B'** 5 passes de somme avec normalisation `> 1B → -1B`
  - **C** Hash strié sur `bigArr` (pas de 7919, 10M itérations)
  - **D** Remplissage `bigArr2` (clone de B)
  - **E** Cross‑corrélation `bigArr[i] * (bigArr2[i] % 100)`
  - **F** Histogramme `hist[bigArr[i] % 2.5M]++`
  - **G** Réduction histogramme

L'analyse classe les manques par **gravité** (impact perf) puis par **catégorie**
(local‑load / heap‑ptr / GEP / arith / structurel / IR shape).

---

## CRITIQUES (impact perf majeur — tight inner loop, 10M+ iter)

### CRIT‑01 — Le cache `heap_ptr_cache_fn` est invalidé par chaque appel non‑pur, builtin compris

**Constat (ligne 188‑193 de `intensive_O0.ll`, dans `for.body31` — remplissage B) :**

```llvm
%add36   = add i32 %mul35, 1013904223        ; state' calculé
store i32 %add36, ptr %state, align 4        ; OK
%load.local.037 = load i32, ptr %state       ; reload immédiat ❌
%srem    = srem i32 %load.local.037, 1000000
%srem38  = call i32 @llvm.abs.i32(i32 %srem, i1 false)  ; ← wipe ici
%sext39  = sext i32 %loop.i.load33 to i64
%heap.ptr.load = load ptr, ptr %bigArr, align 8         ; reload bigArr ❌
%lv.idx40      = getelementptr ... %heap.ptr.load ...
```

**Cause racine** : `expr/calls.rs::call_is_pure` retourne `false` pour
*tout* `HirCallTarget` autre que `Function(_)` (Builtin, Method, Constructor,
Lambda, Import). `lower_call` appelle alors `clear_local_load_cache`, qui
**vide aussi** `heap_ptr_cache_fn` (cache_api.rs:87). L'appel intrinsèque
`@llvm.abs.iN` synthétisé par `abs_idiom` purge la totalité du cache,
forçant un reload `load ptr, ptr %bigArr` à chaque itération.

**Fix proposé** :

  1. Étendre `call_is_pure` : `HirCallTarget::Builtin(id)` est pur si
     `id` ∈ { ABS, NOW } (intrinsèques sans alias). PRINT/PRINTLN/EXIT/SLEEP
     restent impurs (write‑memory).
  2. À terme, ajouter une `purity` table sur `HirProgram` (audit §9.6 ligne
     1281 — déjà tracé) calculée par sema, et lire `f.may_throw` /
     `f.is_pure` au lieu de l'heuristique by‑value‑scalar.

**Gain estimé** : −1 load 8‑byte par itération sur les 6 boucles 10M qui
contiennent un `% N`. ≈ 60M loads supprimés en `-O0`.

---

### CRIT‑02 — Pointeurs heap stockés en alloca alors qu'ils sont monomorphes immutables

**Constat** : `let bigArr : i32[10000000] = i32[10000000]` génère :

```llvm
%bigArr = alloca ptr, align 8
%malloc.arr29 = call ptr @calloc(...)
store ptr %malloc.arr29, ptr %bigArr, align 8
; ... à chaque accès :
%heap.ptr.load = load ptr, ptr %bigArr
```

`bigArr` n'est **jamais** réassigné. À `-O2`, mem2reg promeut tout :
le slot `%bigArr` disparaît, `%malloc.arr29` traverse les BB en SSA pur.
Codegen pourrait faire pareil dès `-O0` si :

  1. `slot_class::run` (sema) classifiait les locals pointer‑like immutables
     comme `SlotClass::Direct` au lieu de `Alloca`. La passe ne le fait
     actuellement que pour les scalaires.
  2. `var_decl::lower_variable_decl` honorerait ce classement en stockant
     directement `LocalSlot::Direct(ptr_value)` sans alloca, comme pour les
     scalaires Direct.

**Conséquence indirecte** : `record_heap_ptr_dominator_stable` deviendrait
inutile pour ce cas — la valeur est déjà directement accessible via le slot
Direct, donc CRIT‑01 cesse aussi de mordre sur `bigArr` / `bigArr2` / `hist` /
`sieve`.

**Gain estimé** : 4 allocas + 6 reload‑par‑itération supprimés sur les boucles
B/C/D/E/F/G. Aligne `-O0` sur ce que mem2reg fait à `-O1+`.

---

### CRIT‑03 — Aucune réutilisation de `sext` SSA‑identique dans le même bloc

**Constat (boucles E et F)** :

```llvm
; for.body105 (cross‑corrélation E)
%sext109 = sext i32 %loop.i.load107 to i64   ; ← cast 1
%idx111  = getelementptr [...], i64 %sext109
%idx.load112 = load i32, ptr %idx111
%sext113 = sext i32 %loop.i.load107 to i64   ; ← cast 2 (identique !)
%idx115  = getelementptr [...], i64 %sext113

; for.body130 (histogramme F)
%sext140 = sext i32 %srem139 to i64           ; cast 1
%lv.idx142 = getelementptr [...], i64 %sext140
%sext143 = sext i32 %srem139 to i64           ; cast 2 — même opérande
%idx144  = getelementptr [...], i64 %sext143
```

**Cause racine** : le cache CSE (`arith_cache`) ne couvre que `ArithOp::{Add,
Sub, Mul, Div, Mod}` (cf. `ArithCacheKey::op_tag` 5 variants). Les **casts**
(`sext`, `zext`, `trunc`, `bitcast`, `ptrtoint`) ne sont pas tracés. Idem pour
les comparaisons (`icmp`).

**Fix proposé** : étendre `arith_cache` en `inst_cache` keyed sur un tag
opcode étendu (Sext, Zext, Trunc, IcmpEq, IcmpSlt, …). LLVM le fera à
`-O1+` via instcombine ; codegen peut l'éviter en amont.

**Gain estimé** : 1 sext de moins par accès dans toute boucle qui indexe
deux fois la même variable d'induction (cas typique : reduction +
write‑back, hash[h]++, cross‑corrélation, …).

---

### CRIT‑04 — Reload `state` après store : le store‑forward du `local_load_cache` ne fire pas pour la séquence Assign + read same‑local

**Constat** :

```llvm
%add36 = add i32 %mul35, 1013904223
store i32 %add36, ptr %state, align 4   ; refresh_local_cache_after_store(state, %add36) appelé
%load.local.037 = load i32, ptr %state  ; should hit cache → %add36, ne hit pas ❌
```

`refresh_local_cache_after_store` insère bien dans `local_load_cache`. Le
read suivant via `cached_local_load(state_id)` devrait retourner `%add36`.
Pourtant le reload est émis. Hypothèse principale : entre les deux lowering
sites, **un autre `record_*` ou clear** intervient — possiblement
`clear_local_load_cache` déclenché par le srem suivant (qui passe par
`signed_div_guard` → `emit_runtime_guard`, lequel pourrait branch‑terminer le
BB et déclencher la rotation).

**À investiguer en priorité** : ajouter une trace dans
`record_local_load` / `cached_local_load` / `rotate_caches_for_current_block`
et rejouer sur un sample minimal `state = state * c + d; let v = state % m;`.
Si le BB rotation se déclenche, hoist le store/load dans le même BB en
préemptant le guard (le guard panic_bb suit, mais l'OK_bb continue). Si la
guard divise effectivement le BB, `refresh_local_cache_after_store` doit
**également** populer `heap_ptr_cache_fn`‑style le suivi cross‑BB pour le
forward de scalaires.

**Gain estimé** : −1 load par itération sur `state`, sumSink, h, pos, primeCount,
primeSinkHash, crossSink, histSink — soit 8 boucles tight × ≥1 reload.

---

### CRIT‑05 — Pas de loop fusion `bigArr` + `bigArr2` (deux boucles 10M identiques back‑to‑back)

**Constat** : les boucles B (`for.body31`, ligne 183) et D (`for.body90`,
ligne 293) lowerent le même corps :

```axle
state = lcg(state);
let v : i32 = state % 1000000;
if (v < 0) { v = 0 - v; }
target[idx] = v;          // bigArr puis bigArr2
```

LLVM ne fuse pas (les deux loops sont séparées par un `printf` en C et un
appel `calloc`). Sema pourrait les fuser **avant codegen** si une analyse
de flots détecte deux boucles à mêmes bornes, sans dépendance carry‑forward
inter‑loop, et que la seule différence est le buffer cible.

**Coût d'implémentation** : grosse passe (alias analysis + dépendance), à
mettre derrière un flag `--fuse-loops` ou `-O3`.

**Gain estimé** : −1 passe complète sur 10M itérations LCG (`mul + add +
srem + abs`) ≈ ‑10% sur l'exécution totale du benchmark.

---

## HAUT IMPACT

### HIGH‑01 — `calloc` + `memset(0)` redondants pour `hist`

**Constat (ligne 337‑339)** :

```llvm
%malloc.arr128 = call align 4 ptr @calloc(i64 2500000, i64 4)  ; déjà zero
store ptr %malloc.arr128, ptr %hist
call void @llvm.memset.p0.i64(ptr align 1 %malloc.arr128, i8 0, i64 10000000, i1 false)  ; redondant
```

Source : `let hist : i32[2500000] = i32[2500000];` (calloc alloue zéro) suivi
de `for (idx of 0..2500000) { hist[idx] = 0; }` (transformé par `array_idioms`
en memset). Les deux écrivent la même donnée.

**Fix proposé** : marquer le buffer comme « zero‑initialized » dans le HIR
(`HirExprKind::MallocArray { count, zeroed: true }`) et faire skipper
`array_idioms` quand le pattern est `memset(0)` immédiatement après une
allocation zeroed. Alternative plus large : codegen détecte `MallocArray →
ArrayFill(0)` adjacents et drop le ArrayFill.

**Gain estimé** : −10MB de stores morts (memset 10MB sur de la mémoire
pré‑zero‑pagée par l'OS — coût mémoire + page‑fault inutile).

---

### HIGH‑02 — Modulo + sgt + sub réductible à un `urem` ou `select` sans flot

**Constat** : pattern récurrent dans 5 boucles (B', E, F, G, prime‑sink) :

```axle
sumSink = sumSink + bigArr[idx];
if (sumSink > 1000000000) {
    sumSink = sumSink - 1000000000;
}
```

LLVM convertit déjà l'`if` en `select` à `-O2` (ligne 156). Mais la sémantique
reste « modulo 1B+1 ». Sur i32 signé, ce **n'est pas** un urem propre (c'est
un wrap normalisé), donc LLVM ne vectorise pas la réduction (chaque iter a
une dépendance sur le `select`).

**Fix proposé (sema)** : reconnaître l'idiome `x = x + e; if x > C then x -= C`
et le réécrire en `x = (x + e) % (C + 1)` ou en un `add‑then‑select`
explicit + `i64` accumulator (i64 ne déborde pas pour 10M*1B et permet la
vectorisation via reduction). Audit §3.x potentiel.

**Gain estimé** : si vectorisation s'enclenche, ×4‑8 sur les boucles B'/E/G
(SIMD i32 add + reduction tree).

---

### HIGH‑03 — `srem ... % 1000000` peut devenir un `urem` quand le dividende est connu non‑négatif

**Constat (ligne 189)** : `%srem = srem i32 %load.local.037, 1000000` puis
`call @llvm.abs.i32(%srem, false)`. Le abs est synthétisé par `abs_idiom`
parce que `state` peut être négatif. Mais en bout de chaîne on veut un index
positif.

**Fix proposé** : si sema peut prouver `state >= 0` (ce qu'il ne peut pas ici
puisque `lcg` peut renvoyer < 0), passer par `urem`. Pour ce cas spécifique,
réécrire `let v = abs(x % c)` en `((x as u32) % c)` quand `c > 0` — produit
le même résultat sans le `srem + abs` chain. Ce serait un peephole HIR
supplémentaire dans `transforms::abs_idiom`.

**Gain estimé** : ‑1 instruction (l'`abs`) par itération B/D/F. ≈ 30M instr
en moins.

---

### HIGH‑04 — Aucune vectorisation auto‑activée (LV‑disable hint posé partout)

**Constat (ligne 461)** : `!9 = !{!"llvm.loop.vectorize.enable", i1 false}`
est attaché à plusieurs loops par `loops::auto_hint::is_strided_scatter`.
Le pattern `sieve[sj] = true` (sieve d'Erato) DOIT rester non vectorisé
(scatter), mais d'autres boucles écrivent contiguous (`bigArr[idx] = v`,
`hist[idx] = ...`) et n'auraient pas dû être tagged.

**Action** : auditer `auto_hint.rs`. Le tag `vectorize.enable=false` ne doit
viser que les boucles dont le store cible un index dérivé d'un load (scatter
indirect), pas un index linéaire de la variable d'induction.

**Gain estimé** : laisser LLVM vectoriser B (LCG), D, B' (sumSink — bloqué
par CRIT‑02 + HIGH‑02 d'abord) → ×4‑8.

---

### HIGH‑05 — `trunc i8 ; xor i1 true` au lieu de `icmp eq i8 0` pour `!arr[i]` sur bool

**Constat (ligne 93‑95, 142‑144)** :

```llvm
%idx.load = load i8, ptr %idx, align 1, !range !7
%trunc = trunc i8 %idx.load to i1
%lnot  = xor i1 %trunc, true
br i1 %lnot, ...
```

À `-O2` (ligne 37) : `%trunc.not = icmp eq i8 %idx.load, 0` direct. Codegen
peut faire pareil dès `-O0` quand le contexte est `Unary(LogicalNot,
Index(bool_array, _))`.

**Fix proposé** : peephole HIR ou codegen direct, recognise `!arr[i]` sur
`boolean[N]` et émet `icmp eq i8 ..., 0` au lieu de `trunc + xor`.

**Gain estimé** : ‑1 instr par accès `!sieve[k]` (boucle prime‑count + boucle
crible). ≈ 10M+10M instr.

---

## MOYEN IMPACT

### MED‑01 — GEP cache miss : deux GEPs identiques émis pour `hist[bin]++`

**Constat (ligne 366‑371)** :

```llvm
%lv.idx142 = getelementptr inbounds [2500000 x i32], ptr %heap.ptr.load141, i32 0, i64 %sext143
%idx144    = getelementptr inbounds [2500000 x i32], ptr %heap.ptr.load141, i32 0, i64 %sext143
```

Même base, même index, même elem ty. La clé `gep_cache` devrait hit. Cause
probable : les deux `sext` (%sext140 et %sext143) sont des SSA *différents*
(CRIT‑03), donc la clé `(base, index, ...)` voit des `index` distincts et
miss. Résoudre CRIT‑03 fixe MED‑01 indirectement.

---

### MED‑02 — `pos < 10000000` puis `pos < 0` testé séquentiellement

**Constat (boucle C, ligne 252‑258)** :

```axle
pos = pos + 7919;
if (!(pos < 10000000)) { pos = pos - 10000000; }
```

Devient :

```llvm
%add71  = add i32 %load.local.15, 7919
%icmp72 = icmp slt i32 %add71, 10000000
%lnot73 = xor i1 %icmp72, true
br i1 %lnot73, label %if.then74, label %if.merge75
```

Le `xor i1 %icmp, true` au lieu d'un `icmp sge i32 %add71, 10000000` direct
(inversion du prédicat plutôt que du booléen). Même catégorie que HIGH‑05.

**Fix** : `peephole` HIR : `Unary(LogicalNot, CmpBinary(Less, x, y))` →
`CmpBinary(GreaterEq, x, y)`. Idem pour LessEq, Greater, GreaterEq, Eq, NotEq.

**Gain estimé** : 1 instr par site `if (!cond)` ; 5‑10 occurrences ici.

---

### MED‑03 — L'instruction `lifetime.start/end` est émise pour les 14 allocas même quand inutiles

**Constat (ligne 49‑75 et 400‑413)** : 14 paires `lifetime.start/end` pour
chaque alloca, avec `i64 -1` (taille inconnue). À `-O2`, LLVM les retire
(elles ne servent qu'au stack‑coloring).

**Fix** : ne les émettre que pour les allocas dont la sema a prouvé une
durée de vie strictement plus courte que le scope fonction (lifecycle audit
3.1.8/9). Pour des `let` au top de la fonction, `lifetime.start` à l'entrée
et `lifetime.end` au ret est sans valeur.

**Gain** : cosmétique IR + petit gain compile‑time (28 calls de moins en
`-O0`). Pas de perf runtime.

---

### MED‑04 — Reload `pos` après `if-then` qui le store‑forward

**Constat (ligne 268‑276, boucle C)** :

```llvm
if.then74:
  %load.local.1576 = load i32, ptr %pos      ; reload alors que pos vient d'être stored
  %sub77 = sub i32 %load.local.1576, 10000000
  store i32 %sub77, ptr %pos
  br label %if.merge75
if.merge75:
  %load.local.14 = load i32, ptr %h           ; nouveau read
  %load.local.1578 = load i32, ptr %pos       ; ❌ reload (pos vient d'être store-forward)
```

Le BB transition `if.then74 → if.merge75` rotate les caches → cache miss
à `if.merge75`. Le store-forward inter‑BB n'existe pas (pas de SSA‑level
phi‑driven cache).

**Fix proposé** : phi‑driven cache. Quand un local est store dans la branche
`then` d'un if simple (no `else`), introduire un phi `[stored, then; loaded,
parent]` à `if.merge` et populer le cache avec le phi. Sophisticated, mais
hoists ~5 reload‑per‑iter loops.

---

### MED‑05 — `srem 100` puis `mul i32 ...` — pas de strength‑reduce sur `% 100` avec dividende contraint

**Constat (boucle E, ligne 326)** : `%srem117 = srem i32 %idx.load116, 100`.
Si `idx.load116` est connu être dans `[0, 1000000)` (ce qu'il est : c'est
un `abs(state % 1000000)` produit par B/D), un `urem` serait correct et plus
rapide. Sema pourrait propager le range `[0, 1000000)` du remplissage de
`bigArr2` jusqu'au point d'usage. Audit §3.x.

---

### MED‑06 — `add nuw nsw` correctement posé sur les inductions, mais pas propagé vers les sext

**Constat** : `%loop.i.inc = add nuw nsw i32 %loop.i.load, 1` est bien
décoré, mais le `sext i32 %loop.i.load to i64` qui suit n'est pas marqué
`nneg`. À `-O2` LLVM le récupère via `zext nneg`. À `-O0` codegen pourrait
émettre `zext nneg i32 %loop.i.load to i64` directement quand le range MD
sur le local prouve `>= 0` (ce qui est le cas pour toute induction `0..N`).

**Gain** : minimal en runtime, mais permet à LLVM de tighter le cost‑model
LV même à `-O0` / `-O1`.

---

### MED‑07 — Heap ptr load reload après chaque appel intrinsèque même non‑aliasing

Subset de CRIT‑01. Mentionné séparément parce qu'il se manifeste dans
**toutes** les boucles avec un `% c` (B, D, F, G).

---

## INFO / COSMÉTIQUE

### INFO‑01 — Allocas top de fonction émises dans l'ordre inverse

L'IR montre :
```
  %histSink = alloca i32
  %hist = alloca ptr
  %crossSink = alloca i32
  ...
  %state = alloca i32
```
Ordre inverse de la déclaration source. Cosmétique, mais peut bouger le stack
frame layout vs gcc/clang. Sans impact perf.

### INFO‑02 — Deux globals `@cstr` distincts pour `"%d\n"` et `"%s\n"`

OK c'est correct (formats différents). Mais rien ne factorise un `printf("%d\n",
x)` partagé — chaque `println(int)` ré‑utilise `@cstr` (même format) déjà.

### INFO‑03 — `noundef` correctement posé sur les params de `lcg`/`hashStep`

Bon point : ces fonctions sont marquées `alwaysinline mustprogress nofree
nosync nounwind readnone willreturn`. C'est le set complet ; rien à gagner.

### INFO‑04 — TBAA bien attaché (`!tbaa !0` etc.)

Le tagging TBAA `axle_i32 / axle_bool / axle_ptr / axle_root` est correct.
Permet à LLVM de ne pas alias‑confondre des reads de types différents.

### INFO‑05 — Boucle while du sieve unrolled × 2 par LLVM (-O2 seulement)

À `-O2`, ligne 32‑65 : LLVM duplique le corps `(si*si < 10M) → check ; si =
si + 2` pour utiliser `or disjoint` au lieu de `add`. Effet bord d'une optim
LLVM, pas codegen.

---

## SYNTHÈSE

| #         | Catégorie         | Gain estimé runtime | Coût impl |
|-----------|-------------------|---------------------|-----------|
| CRIT‑01   | heap_ptr cache    | ‑10‑15 % `intensive` | bas (fix purity rule) |
| CRIT‑02   | slot_class ptr    | ‑10‑15 %             | moyen (sema + codegen) |
| CRIT‑03   | sext CSE          | ‑3‑5 %               | bas (extend arith_cache) |
| CRIT‑04   | local store‑fwd   | ‑5‑8 %               | bas (debug puis hoist) |
| CRIT‑05   | loop fusion B+D   | ‑5 %                 | élevé |
| HIGH‑01   | calloc+memset     | ‑page faults         | bas |
| HIGH‑02   | modulo‑add idiom  | ×4‑8 si SIMD         | moyen |
| HIGH‑03   | abs(x%c) → urem   | ‑3 %                 | bas |
| HIGH‑04   | LV hint trop large| ×4‑8 sur 2 loops     | bas |
| HIGH‑05   | `!bool[i]` → icmp | ‑1 % (10M sites)     | bas |
| MED‑01    | GEP cache miss    | corrigé par CRIT‑03  | — |
| MED‑02    | `!cmp` → inverse  | ‑0.5 %               | bas |
| MED‑03    | lifetime.start    | cosmétique           | bas |
| MED‑04    | phi‑driven cache  | ‑3‑5 %               | élevé |
| MED‑05    | range propagation | ‑1 %                 | élevé |
| MED‑06    | sext → zext nneg  | enable LV @ -O1      | bas |
| MED‑07    | (= CRIT‑01)       |                      |          |

**Top 3 actions priorité** :

  1. **CRIT‑01** (étendre `call_is_pure` aux builtins ABS/NOW) — quelques
     lignes dans `expr/calls.rs`. Quick win majeur.
  2. **CRIT‑02** (slot_class pour pointers immutables) — sema +
     `var_decl::lower_variable_decl`. Aligne `-O0` sur mem2reg.
  3. **CRIT‑03** (étendre `arith_cache` aux casts/icmp) — clé étendue +
     wrappers dans `numeric.rs` / `ops.rs`. Débloque MED‑01.

Les trois levés ensemble ferait probablement gagner 20‑25 % sur `intensive`
en `-O0`, et restreindrait l'écart vis‑à‑vis de `clang -O0` (qui produit
mem2reg‑equivalent IR par construction).
