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

## MOYEN IMPACT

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
| CRIT‑05   | loop fusion B+D   | ‑5 %                 | élevé |
| HIGH‑02   | modulo‑add idiom  | ×4‑8 si SIMD         | moyen |
| MED‑03    | lifetime.start    | cosmétique           | bas |
| MED‑04    | phi‑driven cache  | ‑3‑5 %               | élevé |
| MED‑05    | range propagation | ‑1 %                 | élevé |
| MED‑06    | sext → zext nneg  | enable LV @ -O1      | bas |
