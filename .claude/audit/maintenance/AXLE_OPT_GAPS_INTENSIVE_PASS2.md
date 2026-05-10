# Listing exhaustif des optimisations manquantes — `intensive.axle` (passe 2)

> Compilation : `dev` @ commit `c3a06ef` (passe 1 du listing déjà appliquée).
> Source : `tests/debug/intensive.axle` (113 L).
> IR comparées : `tests/debug/intensive_O0.ll` (423 L) vs
> `tests/debug/intensive_O2.ll` (511 L).
> Date : 2026-05-09.

État de référence après la passe 1 : 14→10 allocas, 174→155 SSA‑values
en `main`, 0 reload heap‑pointer, 0 memset(0) redondant. Les gaps qui
restent sont plus pointus mais plusieurs sont à coût bas. Le listing
ci‑dessous est **intégralement nouveau** (pas un re‑listing de la passe 1).

---

## CRITIQUES (≥ 5 % runtime sur tight loop)

### N2‑CRIT‑01 — Le `trunc i8→i1` orphelin reste émis après la peephole HIGH‑05

**Ligne 83‑85, dans la boucle Erato (while.body)** :
```llvm
%idx.load = load i8, ptr %idx, align 1, !tbaa !3, !range !5
%trunc    = trunc i8 %idx.load to i1     ; ← orphelin, jamais consommé
%lnot     = icmp eq i8 %idx.load, 0      ; ← le résultat utile
br i1 %lnot, label %if.then, label %if.merge
```

Idem ligne 131‑133 (boucle prime‑count). Le peephole HIGH‑05 (passe 1)
détecte la chaîne `trunc → xor i1 …, true` et émet directement un
`icmp eq`. Mais le `trunc` original a déjà été émis dans le BB courant
par `lower_expr(operand)` *avant* que `unary` voie l'opérande. Le
`trunc` reste donc dans l'IR comme dead instruction. LLVM le retire à
‑O1+ via instcombine ; à ‑O0 il pollue chaque accès `!sieve[k]` /
`!arr[i]` sur un tableau bool.

**Cause racine** : `unary::lower(LogicalNot)` consomme un
`BasicValueEnum` déjà inséré ; il ne peut pas effacer le trunc parent
sans un appel explicit à `inst.erase_from_basic_block()`.

**Fix** : après émission de l'`icmp eq` dans la branche peephole,
appeler `inst.erase_from_basic_block()` sur le `trunc` détecté
(`InstructionOpcode::Trunc`). Le trunc n'a plus d'usage après la
substitution → erase est sûr.

**Gain** : ‑1 instr par `!bool[i]` site. ≈ 20M instr en moins sur
`intensive` (sieve 10M + prime‑count 10M).

---

### N2‑CRIT‑02 — Dead store elimination intra‑BB absente

**Ligne 263‑267 (boucle hash strié C)** :
```llvm
%call  = call i32 @hashStep(i32 %load.local.14, i32 %idx.load78)
store i32 %call, ptr %h, align 4, !tbaa !0      ; ← DEAD
%mul79 = mul i32 %call, 1234567
%add80 = add i32 %call, %mul79
store i32 %add80, ptr %h, align 4, !tbaa !0     ; ← écrase la précédente
```

Source Axle :
```axle
h = hashStep(h, bigArr[pos]);   // 1er store
h = h + h * 1234567;            // 2ème store, dans la foulée
```

Codegen lowere chaque assignation comme un store séparé. Aucun
mécanisme ne détecte que le premier store est immédiatement écrasé
par le second dans le même BB sans intercalage de read.

**Fix** : ajouter une passe DSE (dead‑store elimination) intra‑BB
dans codegen, ou (plus en amont) dans `transforms::dce` côté sema.
La sema‑side serait : traverser les stmts d'un block, repérer deux
`Assign(target=X)` consécutifs sans intercalage de `read(X)`,
supprimer le premier.

**Gain** : ‑1 store / iter dans la boucle C (10M iter). Plus
généralement, supprime tous les `x = f(x); x = g(x);` consécutifs.

---

### N2‑CRIT‑03 — Cross‑BB store‑forwarding (mem2reg‑lite) toujours absent

**Pattern récurrent** (line 198, 210, 224, 239, 246, 252, 258, 259, 277, 306, 313, 357, 368) :

```llvm
for.body47:
  %load.local.11 = load i32, ptr %sumSink, align 4   ; reload chaque iter
  %sext51 = sext i32 %loop.i.load49 to i64
  %idx52  = ...
  ...
  store i32 %add54, ptr %sumSink, align 4
  ; chemin if-then puis if.merge57 :
  br ... if.merge57
if.merge57:
  %loop.i.inc60 = add nuw nsw i32 %loop.i.load49, 1
  br label %for.header46
```

La rotation des caches sur transition de BB efface le `local_load_cache`,
ce qui force un nouveau `load` à chaque entrée de `for.body47`.

**8 locals scalars** restent en alloca + reload‑par‑iter : `state`,
`sumSink`, `h`, `pos`, `primeCount`, `primeSinkHash`, `crossSink`,
`histSink`.

**Fix** : passe mem2reg‑lite côté codegen ou côté sema. Côté sema c'est
plus naturel car la passe a accès au CFG HIR (if/while/for) et peut
décider :

- Pour chaque local scalaire `Alloca` mutated : reconstruire les writes
  comme un graph SSA‑phi sur les BB de jointure.
- Marquer comme `SlotClass::PhiDriven` (nouvelle variante) ou
  remplacer par un AST de `phi` explicites au niveau HIR.
- Codegen voit ces phi‑driven et émet directement un `phi` LLVM en
  tête de chaque BB de jointure.

**Coût d'implémentation** : élevé (≈ 500 LOC + tests + audit semantic).
C'est le travail le plus lourd mais aussi le plus impactant : équivaut
à `‑O0 → ‑O1` pour les scalaires.

**Gain** : ‑8 reload‑par‑iter sur 5 boucles principales (10M iter).
Élimine ≈ 80M load/store. Le coup principal restant pour fermer l'écart
‑O0/‑O1.

---

## HAUT IMPACT

### N2‑HIGH‑01 — `hashStep` pas inliné malgré `alwaysinline` (inline_trivial trop conservateur)

**Ligne 263** : `%call = call i32 @hashStep(...)` est conservé. Pourtant la
fonction est marquée `alwaysinline mustprogress nofree nosync nounwind
readnone willreturn` (line 38) — exactement le même set que `lcg` (qui
**est** inliné, lignes 174‑175 émettent `mul + add` directement).

**Différence** : `lcg(state)` a 1 paramètre, `hashStep(h, v)` en a 2. Si
`transforms::inline_trivial::is_trivial` rejette les fonctions à 2 params,
c'est un faux négatif : le corps `h*31 + v` est trivial, l'inlining
est gratuit.

**Fix** : auditer `inline_trivial::is_trivial` et étendre la détection
aux corps multi‑param. Le critère doit rester sur la *taille du corps*
et la *trivialité du retour*, pas sur le nombre de paramètres.

**Gain** : ‑1 call/iter (10M iter dans la boucle C). LLVM inline à
‑O1+ (‑O2 IR ne contient plus `hashStep`), mais à ‑O0 axle paie le call
+ le post‑call exception poll skipping conservation logic.

---

### N2‑HIGH‑02 — Pas de strength‑reduction `x + x*c → x*(c+1)`

**Ligne 265‑266 (boucle hash C)** :
```llvm
%mul79 = mul i32 %call, 1234567
%add80 = add i32 %call, %mul79          ; %call * 1234568
```

Source : `h = h + h * 1234567`, c'est mathématiquement `h * 1234568`.
LLVM le fusionne à ‑O2 (line 364 : `%add84.1 = mul i32 %add.i.1, 1234568`).

**Fix** : peephole HIR dans `transforms::peephole` : si le pattern est
`Add(Local(x), Mul(Local(x), Lit(c)))` → `Mul(Local(x), Lit(c+1))`,
réécrire. Symétrique pour `Sub(Local(x), Mul(Local(x), Lit(c)))` →
`Mul(Local(x), Lit(1‑c))`.

**Gain** : ‑1 add/iter (10M iter) sur cette boucle. Pattern visible
ailleurs dans du code utilisateur typique (`x + 2*x = 3*x`, …).

---

### N2‑HIGH‑03 — Sext `i32→i64` non remplacé par `zext nneg` pour les inductions for‑of à `lo` non‑négatif

**Lignes 79, 112, 129, 211, 260, 283, 299, 334, 339, 358** : presque
tous les sites de GEP pour les boucles `for (i of 0..N)` émettent
`sext i32 to i64`. L'IR ‑O2 émet `zext nneg` (line 80, 132, 150, etc.)
parce que LLVM dérive `i >= 0` du seed `phi [0, …]` + increment `add nuw
nsw …, 1`.

À ‑O0, `mem/index.rs::compute_index_gep` émet aveuglément `sext`. La
forme `zext nneg` est strictement supérieure : (a) marque l'invariant
non‑négativité explicitement, (b) débloque des optimisations de range
même sans mem2reg.

**Fix** : tracker dans `EmitState` les locals connus non‑négatifs (les
inductions `for‑of` avec `lo >= 0` littéral). À l'émission du sext,
consulter ce set : si l'opérande est dans le set, émettre `zext` (avec
flag `nneg` via `LLVMSetNNegFlag` côté llvm‑sys, ou le helper
inkwell équivalent).

**Gain** : ‑1 step de range‑propagation pour LLVM downstream. Activable
même à ‑O1 (instcombine reconstruit, mais on évite le travail).

---

## MOYEN IMPACT

### N2‑MED‑01 — Reload de `%si` dans la boucle interne du sieve (LICM)

**Ligne 115 (while.body5, fill du sieve)** :
```llvm
while.body5:
  %load.local.48 = load i32, ptr %sj, align 4
  %sext9 = sext i32 %load.local.48 to i64
  %lv.idx = getelementptr inbounds [10000000 x i8], ptr %malloc.arr, i32 0, i64 %sext9
  store i8 1, ptr %lv.idx, align 1, !tbaa !3
  %load.local.310 = load i32, ptr %si, align 4   ; ← LICM : si invariant dans cette boucle
  %add = add i32 %load.local.48, %load.local.310
  store i32 %add, ptr %sj, align 4, !tbaa !0
  br label %while.header4, !llvm.loop !6
```

`%si` est le compteur de la boucle externe ; il est constant dans la
boucle interne. Pourtant rechargé à chaque iter. Loop‑Invariant Code
Motion absent à ‑O0.

**Fix structurel** : c'est un sous‑cas de N2‑CRIT‑03 (cross‑BB store
forwarding). Une fois mem2reg‑lite en place, `%si` devient un phi/SSA
disponible directement.

**Fix tactique** : si on détecte qu'un local n'est *jamais* écrit dans
la boucle interne courante (signal côté HIR), faire un load unique en
préheader et le réutiliser. Demande une analyse de mutation par
sous‑boucle.

---

### N2‑MED‑02 — `srem i32 …, 100` quand le dividende est connu non‑négatif

**Ligne 304 (boucle E, cross‑correlation)** :
```llvm
%idx.load107 = load i32, ptr %idx106, align 4, !tbaa !0  ; bigArr2[i]
%srem108     = srem i32 %idx.load107, 100
```

`bigArr2` a été rempli plus haut avec `abs(state % 1000000)` : tous les
éléments sont dans `[0, 1000000)`. Donc `bigArr2[i] >= 0`, et
`srem ≥ 0` ; un `urem` produit le même résultat. Mais sans propagation
de range entre boucles (du fill au use), codegen n'a pas l'info.

**Fix** : sema doit propager le range de la valeur stockée dans le
buffer. Type‑level info : `let bigArr2 : i32[N](0..1000000)` syntax‑sugared,
ou inférence backward depuis le pattern `abs(_ % 1000000)`. Audit MED‑05
de la passe 1, toujours pertinent.

---

### N2‑MED‑03 — `icmp slt` au lieu d'`icmp ult` pour les bornes de boucle non‑négatives

**Lignes 125, 169, 191, 206, 235, 273, 295, 330, 353** : tous les
tests de fin de boucle for‑of émettent `icmp slt i32 %loop.i.load, N`.
À ‑O2 LLVM dérive `i >= 0` et émet `icmp ult` (line 122, 144, etc.).

Même cause que N2‑HIGH‑03. Fix : tracker les inductions non‑négatives
et émettre `icmp ult` directement.

---

### N2‑MED‑04 — Lifetime.start/end pour 10 allocas, redondant avec `alloca` à l'entrée

**Lignes 49‑67 et 371‑380** : 10 paires de `lifetime.start.p0` /
`lifetime.end.p0` avec `i64 -1` (taille inconnue). L'IR ‑O2 les
strippe.

À ‑O0 ces calls servent au stack coloring du backend. Pour des allocas
en entry block dont la liveness s'étend sur toute la fonction (cas de
tous les locals top‑level), le bénéfice est nul : aucun overlap
possible avec d'autres allocas, donc rien à colorier.

**Fix** : ne pas émettre `lifetime.{start,end}` pour les allocas de
top‑level locals (ceux dont la liveness est full‑function). Ne les
garder que pour les allocas créées dans des scopes plus étroits
(ex : variables de boucle promues à scope plus petit, futures locals
liées à un `if`/`match` arm).

**Gain** : ‑20 calls à ‑O0 sur `intensive`. Cosmétique, mais simplifie
l'IR pour le lecteur humain.

---

### N2‑MED‑05 — Le `trunc i8→i1` est dead à 100 % côté LLVM mais reste émis

Identique à N2‑CRIT‑01 (même symptôme), mais l'angle ici est : la sema
*pourrait* éviter d'introduire le `trunc` du tout. La lowering de
`HirExprKind::Index` sur un `boolean[N]` produit un load i8 puis un
trunc à i1 (la valeur HIR a type Bool). Si la cible immédiate est
un `LogicalNot`, le trunc est inutile.

**Cas plus large** : tout code consommateur d'un `i1` qui n'a besoin
que d'un `i8 != 0` peut se dispenser du trunc.

**Fix** : codegen peut détecter, au site où le trunc est émis, si la
valeur va être consommée par un `LogicalNot` / `branch` immédiat. Ou
plus simplement : émettre toujours `icmp eq i8 …, 0` au lieu de `trunc`
pour les loads de bool array. Coûte 1 icmp au lieu de 1 trunc — même
nombre d'instructions, mais sans le trunc orphelin.

---

### N2‑MED‑06 — Phi de boucle de `pass of 0..5` jamais utilisé

**Lignes 189‑195** :
```llvm
for.header41:
  %loop.i.load44 = phi i32 [ 0, %for.exit32 ], [ %loop.i.inc61, %for.exit48 ]
  %loop.i.cmp45  = icmp slt i32 %loop.i.load44, 5
  br i1 %loop.i.cmp45, label %for.body42, label %for.exit43

for.body42:                                       ; preds = %for.header41
  br label %for.header46
```

`pass` est l'index de la boucle externe sumSink (5 passes). Le corps
*n'utilise jamais `pass`*, juste comme drapeau de répétition. LLVM
unrolle complètement à ‑O2 (5 copies du sumSink loop). À ‑O0 c'est un
phi inutile.

**Fix** : sema détecte les for‑loops dont le compteur est **dead**
dans le corps (jamais lu) et émet une boucle simplifiée : `i = 0;
while (i < N) { …; i = i + 1; }` sans phi pour `i` (une simple alloca
i32 que mem2reg promouvra). Ou directement un `repeat N times { … }`
(unroll par sema si `N` constant petit).

**Gain** : peephole côté HIR. Sur cette boucle, sauve 1 phi + 1
incrément + 1 cmp → trivial mais nettoie le pattern.

---

## INFO / COSMÉTIQUE

### N2‑INFO‑01 — Format strings `@cstr` et `@cstr.1` dupliqués alors qu'ils auraient pu fusionner

`@cstr = "%d\n"` et `@cstr.1 = "%s\n"` sont deux globals distincts.
Différents contenus, ne peuvent pas fusionner. Mais : si plusieurs
`println(int)` utilisent tous `"%d\n"`, ils partagent bien `@cstr` (un
seul global). Donc OK.

### N2‑INFO‑02 — Allocas dans l'ordre inverse de déclaration source

Voir prior INFO‑01. Inchangé. Pas de gain.

### N2‑INFO‑03 — `add nuw nsw` correctement posé sur les `loop.i.inc`

Bon point. Inchangé.

### N2‑INFO‑04 — Le hint `vectorize.enable=false` reste correctement narrow

Une seule MD `!7` attachée au sieve inner loop. Comportement attendu.

### N2‑INFO‑05 — `lcg` est inliné, `hashStep` ne l'est pas

Couvert par N2‑HIGH‑01.

### N2‑INFO‑06 — Le pattern `if (x > C) x -= C` reste structuré comme `if-then` au lieu d'un `select`

À ‑O2 LLVM convertit (`%spec.select = select i1 %icmp22, i32 %sub, i32 %add21`,
line 97). À ‑O0 axle garde la structure if‑then‑merge avec phis sur
le merge. Convertir à `select` au niveau HIR est risqué (changement
sémantique sur fonctions impures dans la branche, ce qui n'est pas le
cas ici — `x ‑= C` est pur — mais nécessite l'analyse).

**Fix optionnel** : peephole HIR : `if (cond) { x = pure_expr; }` →
`x = if cond then pure_expr else x;` quand `pure_expr` est sans effet
de bord. Sema convertit en `select` côté codegen.

---

## SYNTHÈSE

| #            | Catégorie          | Gain estimé | Coût impl |
|--------------|---------------------|-------------|-----------|
| N2‑CRIT‑01   | erase trunc orphelin| ‑20M instr  | bas (5 LOC) |
| N2‑CRIT‑02   | DSE intra‑BB        | ‑1 store/iter | moyen |
| N2‑CRIT‑03   | mem2reg‑lite        | ‑80M load/store | élevé (500 LOC) |
| N2‑HIGH‑01   | hashStep inline     | ‑1 call/iter | bas (audit `is_trivial`) |
| N2‑HIGH‑02   | `x + x*c → x*(c+1)` | ‑1 add/iter | bas (peephole HIR) |
| N2‑HIGH‑03   | sext → zext nneg    | range info  | moyen |
| N2‑MED‑01    | LICM `%si` reload   | ‑1 load/iter | sous‑cas N2‑CRIT‑03 |
| N2‑MED‑02    | srem → urem range   | ‑1 srem (cycle) | élevé |
| N2‑MED‑03    | icmp slt → ult      | range info  | moyen (cf N2‑HIGH‑03) |
| N2‑MED‑04    | lifetime.start prune| 20 calls    | bas |
| N2‑MED‑05    | bool[i] sans trunc  | redondant N2‑CRIT‑01 | — |
| N2‑MED‑06    | phi sur counter mort| 1 phi+inc+cmp | bas |

**Top 4 actions priorité** :

  1. **N2‑CRIT‑01** (erase trunc orphelin) — quick win, 5 LOC, gain énorme.
  2. **N2‑HIGH‑01** (audit `is_trivial`) — un fichier sema, gain immédiat
     sur tout code hashStep‑like.
  3. **N2‑HIGH‑02** (peephole `x + x*c`) — peephole HIR, 30 LOC.
  4. **N2‑CRIT‑02** (DSE intra‑BB) — moyen, mais ferme une catégorie
     entière de pessimisations consécutives.

**Top action différée volontairement** : N2‑CRIT‑03 (mem2reg‑lite). C'est
*la* feature qui ferme l'écart ‑O0/‑O1 mais c'est un projet en soi
(~500 LOC + audit semantic + tests). À planifier comme un
« lot mem2reg » dédié.

Estimé en cumulé pour les 4 priorités du top : ‑5 à ‑10 % runtime
intensive ‑O0, IR plus propre pour lecture humaine.
