# Les closures capturent la variable, pas une copie

> **Statut.** Le principe est décidé (2026-11-24) : une lambda voit les variables de sa
> fonction comme la fonction les voit. Les cases de la matrice, les diagnostics et le
> découpage en phases sont une proposition à valider. Rien n'est construit. Ce plan remplace
> la remédiation 3.12 de [`../../decisions/2026-11-23-syntax-review-v0.23.md`](../../decisions/2026-11-23-syntax-review-v0.23.md)
> (D14), qui gardait la copie et l'interdiction d'écrire.

## Ce que fait le compilateur aujourd'hui

Vérifié dans `hir_builder/expr/ctrl/lambda.rs`, `lambda_capture.rs` et
[`../../../docs/language/concurrency-and-closures.md`](../../../docs/language/concurrency-and-closures.md) :

| Forme | Aujourd'hui |
|---|---|
| lire un scalaire ou un `Shared<T>` de la fonction | copié dans l'environnement **à la création** |
| lire une `string`, un struct, un objet, un tableau | refusé (E0731) |
| réassigner une variable capturée | refusé (E0733) |
| lire `self`, imbriquer une lambda qui capture | refusé (E0700) |
| une lambda qui capture, passée à `spawn` ou vivante après un `await` | refusé (E0734) |

La copie à la création donne ceci, sans diagnostic :

```axle
var count = 1;
let f : () => i32 = () => count;
count = 5;
f();          // 1 en Axle ; 5 en JS, Kotlin, Swift, C#, Python
```

Une `string` n'est pas comptée par référence : c'est un buffer possédé ou un littéral
statique ([`../../../docs/codegen/types/type-mapping.md`](../../../docs/codegen/types/type-mapping.md#string-representation)).
La remédiation de la revue (« string = ref-bump ») repose donc sur un fait faux.

## Le principe

**Une lambda voit les variables de sa fonction comme la fonction les voit.** Elle lit leur
valeur au moment où elle s'exécute, et réassigne un `var` comme la fonction le ferait. Elle
n'a aucun droit de plus que le code écrit à sa place : un `let` reste figé, un paramètre
simple reste en lecture seule.

```axle
var total = 0;
xs.forEach((x : i32) => { total = total + x; });   // total accumule
```

Deux questions décident de chaque cas, et rien d'autre :

```
  ┌────────────────────────────┐      ┌──────────────────────────────────────┐
  │ que fait la lambda du nom ?│      │ combien de temps vit la lambda ?     │
  ├────────────────────────────┤      ├──────────────────────────────────────┤
  │ lit                        │      │ locale : elle ne survit pas à la     │
  │ réassigne (un var)         │  ×   │   fonction (appelée, passée à un     │
  │ écrit le contenu           │      │   paramètre simple, gardée dans un   │
  │                            │      │   local qui ne sort pas)             │
  │                            │      │ échappante : retournée, rangée dans  │
  │                            │      │   un champ ou une collection, passée │
  │                            │      │   à un paramètre own                 │
  │                            │      │ concurrente : spawn, Thread, ou      │
  │                            │      │   vivante après un await             │
  └────────────────────────────┘      └──────────────────────────────────────┘
```

La durée de vie est un fait que sema calcule déjà : l'analyse d'échappement choisit
aujourd'hui le tier de l'environnement (pile ou tas).

## La matrice

| La lambda capture… | locale | échappante | concurrente |
|---|---|---|---|
| un `let` d'une valeur sans ressource (nombre, `bool`, `char`, enum, struct de données) | copie, indiscernable d'une lecture : ✓ | copie : ✓ | copie : ✓ |
| un `let` d'une valeur à ressource (`string`, struct qui tient un buffer) | lecture en place : ✓ | **transfert** si la fonction ne relit plus le nom après la création ; sinon refusé, hint `let mine = copy x;` puis capturer `mine` | comme échappante, et le transfert doit franchir le thread (règle des arguments de thread : « Shared ou own ») |
| un `let` d'une référence (objet, `T[]`) | lecture en place, écriture du contenu si la fonction peut l'écrire : ✓ | **transfert** au dernier usage ; sinon refusé, hint `share` | refusé sauf `Shared<T>` |
| un `Shared<T>` | ✓ | co-possession, comme aujourd'hui : ✓ | ✓ (compte atomique) |
| un `var` (tout type) | **par adresse** : lit et réassigne l'emplacement de la fonction, sans coût : ✓ | **cellule** : la variable vit dans un bloc sur le tas partagé par la fonction et la lambda ; si la fonction ne la relit plus, transfert simple sans cellule | refusé : deux tâches réassigneraient la même variable ; hint `Shared<T>` |
| un paramètre simple | lecture : ✓ | valeur sans ressource : copie ✓ ; emprunt d'un objet, d'un tableau ou d'une valeur à ressource : refusé, la lambda survivrait à l'emprunt (la famille E0513) | refusé de même |
| un paramètre `mut` | lecture et écriture du contenu chez l'appelant : ✓ | refusé : elle écrirait chez l'appelant après le retour | refusé |
| un paramètre `own` | comme un `let` que la fonction possède | comme un `let` | comme un `let` |
| `self` | comme un paramètre simple ; dans une méthode `mut self`, écriture des champs : ✓ | refusé, hint : capturer dans des `let` les champs dont la lambda a besoin | refusé |
| la variable d'un `for … of` | une liaison neuve par tour : chaque lambda voit son élément : ✓ | idem : ✓ | selon le type, comme un `let` |
| la variable d'en-tête d'un `for (var i = …; …; …)` | par adresse : ✓ | **une liaison par tour**, comme `let` dans un `for` en JS : chaque lambda garde le `i` de son tour (voir *Questions ouvertes*) | refusé, comme un `var` |
| un global `var` | lu et réassigné en place, aucune capture : ✓ | ✓ | règles des globaux |
| une lambda qui capture elle-même | ses captures se composent : la lambda interne capture depuis l'environnement de l'externe, avec les mêmes règles | idem | idem |

Le transfert ne change pas ce que le programme observe : le nom n'est plus lu après la
création, donc personne d'autre ne voit la valeur. C'est la même preuve que celle d'un
déplacement à la dernière lecture.

## Ce que deviennent les diagnostics

| Code | Aujourd'hui | Après |
|---|---|---|
| E0731 | toute capture d'une valeur non scalaire | une lambda échappante capture une valeur à ressource ou une référence que la fonction relit ensuite ; le hint dit `copy` ou `share` |
| E0733 | toute écriture d'une capture | retiré : réassigner un `var` capturé est la règle. Réassigner un `let` reste E0004, comme partout |
| E0734 | toute lambda qui capture, passée à `spawn` ou vivante après un `await` | une lambda concurrente qui capture un `var`, un emprunt ou une référence non partagée |
| E0700 | `self` et l'imbrication | `self` dans une lambda échappante ou concurrente seulement |
| nouveau | — | une lambda échappante capture un paramètre emprunté ou `mut` (rattaché à la famille E0513 ou un code neuf, à décider à l'implémentation) |

## Ce que sema décide, ce que codegen lit

Sema estampille chaque capture d'un mode, que codegen transcrit sans le re-dériver :

| Mode | Quand | Environnement |
|---|---|---|
| `Copy` | valeur sans ressource, ou lambda qui ne fait que lire un `let` | la valeur |
| `Address` | `var`, référence ou valeur à ressource, lambda locale | l'adresse de l'emplacement de la fonction |
| `Cell` | `var` capturé par une lambda échappante et relu par la fonction | un pointeur vers une cellule partagée, libérée quand ses deux détenteurs l'ont lâchée |
| `Transfer` | valeur ou référence capturée par une lambda échappante, nom plus relu | la valeur, que l'environnement possède et libère |

La cellule est un bloc à compte non atomique : la règle de la colonne *concurrente* garantit
qu'elle ne franchit jamais un thread. Sa libération passe par `drop_insertion`, comme celle de
tout bloc possédé.

## Phases

1. **Lambdas locales et `var` par adresse.** C'est le gros du besoin (`forEach`, `sort`,
   `map`, accumulateurs, compteurs). E0733 tombe pour elles, et les captures de `string`,
   de struct, d'objet et de tableau deviennent des lectures en place.
2. **Lambdas échappantes : `Copy` et `Transfer`.** E0731 se réduit au cas où la fonction
   relit le nom.
3. **Cellules** pour un `var` capturé par une lambda échappante que la fonction relit.
4. **`self` et l'imbrication** (E0700).
5. **Concurrence** : ouvrir à `spawn` les lambdas qui ne capturent que des copies ou des
   `Shared<T>`.

Chaque phase a ses samples : un `compile_pass` qui montre l'écriture vue des deux côtés
(code de sortie distinct par cas), un `compile_fail` par refus, et l'équilibre des
allocations compté en `-O 0` (en `-O 2`, LLVM efface les allocations que rien ne lit ;
voir `§843` du ledger).

## Questions ouvertes

1. **Le `var` d'en-tête d'un `for` C.** Une liaison par tour évite le piège historique du
   `var` en JS (toutes les lambdas voient le dernier `i`). L'autre réponse est de refuser
   qu'une lambda échappante le capture. La liaison par tour est le choix de JS depuis ES6 et
   de C# depuis la version 5 ; c'est la recommandation.
2. **Une référence encore relue, capturée par une lambda échappante.** Refuser avec un hint
   `share` garde la règle « aucun compte de références implicite ». La promotion implicite en
   `Shared<T>` serait plus douce, mais elle cacherait un coût et un changement de
   représentation. Recommandation : refuser.
3. **Le mot pour une capture par copie voulue.** Avec le principe, `let snapshot = count;`
   puis capturer `snapshot` suffit, et aucune syntaxe de liste de captures (`[count]`) n'est
   nécessaire. Recommandation : ne pas en ajouter.
