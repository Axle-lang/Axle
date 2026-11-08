# Axle — Range Types, Relational Analysis & Multidimensional Iteration

**Statut :** Proposition de conception  
**Périmètre :** Types primitifs, analyse statique, boucles `for`, itération multidimensionnelle, matrices et tenseurs.

> **Ajouté au dépôt le 2026-11-06** (source : `writing-block.md`). Le suivi
> actionnable est l'entrée de ledger `§485` (`features.md`). Ce document est le
> plan ; la surface ci-dessous est celle de la proposition, **pas** celle du
> Axle d'aujourd'hui — voir la note d'intégration ci-dessous avant de lire un
> exemple comme compilable.

## Note d'intégration à la surface actuelle (2026-11-06)

Le corps du document garde sa syntaxe d'origine. Pour l'implémentation, les
correspondances suivantes s'appliquent :

| Proposition | Axle aujourd'hui |
|---|---|
| `for i in 0..100` | `for (i of 0..100)` — le `in` et le `step` ne parsent pas |
| `usize` | n'existe pas (**E0014**) ; utiliser `u64` (index et longueurs sont `i64`) |
| `[i32; 100]` | `i32[100]` (tableau statique inline) ; `i32[]` pour un buffer |
| `let a: i32<0..100>` | à trancher : `<…>` après un nom est déjà la syntaxe des génériques |
| `fn f(x : T) -> U` | `fn f(x : T) : U` (le `->` est une proposition de la revue API) |
| `Matrix<T, ROWS, COLS>` | demande des **const generics** dimensionnels, absents aujourd'hui |

**Trois décisions de surface à prendre avant la phase 1** :

1. **Bornes vs génériques.** `i32<0..100>` se parse comme `i32` appliqué à des
   arguments génériques. Il faut une orthographe non ambiguë — par exemple
   `i32 range 0..100`, `i32[0..100]`, ou un `where` — et la fixer par un
   `compile_pass` / `compile_fail`.
2. **`for` multidimensionnel.** `for (x, y) of (0..w, 0..h)` réutilise le
   `for…of` ; il faut décider si le tuple de ranges est un itérable natif
   (comme un range) ou une forme dédiée. L'ordre de parcours doit être écrit
   dans la spec, pas laissé au codegen.
3. **Const generics.** `Matrix<T, R, C>` et `Tensor<T, …>` exigent des
   paramètres de dimension au niveau du type. Axle n'a que des génériques de
   type ; c'est un prérequis, pas un détail de la phase 6.

**Ce qui existe déjà et ne doit pas être réécrit** :

- `hir_analyses::bounds` (value-range) et `hir_analyses::relational` : les
  domaines d'intervalles, de différences et de congruences existent déjà, avec
  l'élision de bornes. La phase 2 est une **extension** de ces domaines, pas un
  second moteur.
- `.claude/audit/proposals/types-and-contracts/refinement-contracts.md` : `@requires` / `@ensures` /
  `@effect` — la moitié « contrats » du §4.4.
- `new T[n]` (02de94eb2) : le buffer dynamique de la phase 6 est déjà là.
- `for (i of 0..n)` : l'inférence d'intervalle de la variable de boucle
  (`loop_bounds_hoist`, `lowering-time bounds`) est déjà branchée.

---

# 1. Objectifs

Étendre Axle afin que le compilateur puisse connaître et exploiter les propriétés numériques des valeurs, aussi bien lorsqu'elles sont déclarées explicitement que lorsqu'elles sont déduites au cours de l'analyse du programme.

Les objectifs principaux :

1. Déclarer des bornes numériques directement dans les types primitifs.
2. Vérifier statiquement les contraintes lorsque c'est possible.
3. Insérer des vérifications runtime uniquement lorsqu'elles sont nécessaires.
4. Déduire automatiquement des intervalles et propriétés numériques.
5. Propager ces informations à travers les opérations, fonctions, conditions et boucles.
6. Exploiter les garanties pour supprimer des vérifications et optimiser le code.
7. Donner aux boucles `for` une sémantique numérique suffisamment précise pour permettre des optimisations avancées.
8. Introduire une syntaxe native d'itération multidimensionnelle.
9. Fournir des types `Vector`, `Matrix` et éventuellement `Tensor` exploitant les dimensions statiques.

Le principe fondamental :

> Toute propriété numérique prouvée par le compilateur doit pouvoir devenir une information exploitable par les étapes suivantes du pipeline, notamment le Sema et le Codegen.

---

# 2. Bornes directement dans les types primitifs

## 2.1. Syntaxe

Permettre de déclarer des intervalles numériques directement après un type primitif.

```axle
struct Thing {
    pub amount: i32<0..>
    pub multiplier: i16<10..50>
    pub temperature: f32<-20.0..80.0>
}
```

Exemples :

```axle
i32<0..100>
i32<10..>
i32<..100>
i32<-50..50>

u64<1024..>
f32<0.0..1.0>
```

Les bornes sont inclusives.

| Type | Signification |
|---|---|
| `i32<0..100>` | Valeur comprise entre 0 et 100 |
| `i32<10..>` | Valeur supérieure ou égale à 10 |
| `i32<..100>` | Valeur inférieure ou égale à 100 |
| `i32<-50..50>` | Valeur comprise entre -50 et 50 |
| `u64<1024..>` | Valeur supérieure ou égale à 1024 |

Les bornes doivent être compatibles avec le domaine du type primitif sous-jacent.

Une contrainte vide ou impossible doit être rejetée à la compilation.

## 2.2. Nature des types à bornes

Un type à bornes représente un type primitif accompagné d'une contrainte sur ses valeurs.

Par exemple :

```axle
i32<0..100>
```

reste fondamentalement un entier `i32`, avec une garantie supplémentaire.

Il ne doit pas nécessiter un wrapper, une allocation ou une représentation mémoire différente.

La contrainte est une propriété du type, pas une structure de données supplémentaire.

## 2.3. Affectations et vérifications

Le compilateur doit vérifier les affectations en fonction des garanties disponibles.

```axle
let amount: i32<0..100> = 50
```

Accepté : la valeur est connue et respecte la contrainte.

```axle
let amount: i32<0..100> = 150
```

Erreur de compilation : la valeur est connue et viole la contrainte.

Pour une valeur dont l'intervalle est inconnu :

```axle
fn setAmount(value: i32) {
    let amount: i32<0..100> = value
}
```

Le compilateur doit insérer une vérification runtime.

Conceptuellement :

```axle
if value < 0 || value > 100 {
    // Violation de contrainte
}
```

La vérification doit utiliser le mécanisme d'erreur natif d'Axle.

Si le Sema peut prouver que la valeur respecte déjà la contrainte, aucune vérification ne doit être générée.

## 2.4. Mutabilité

Les garanties doivent rester valides après chaque mutation.

```axle
let mut amount: i32<0..100> = 50

amount = 75 // Valide
amount = 150 // Vérification ou erreur selon les garanties disponibles
```

Le compilateur ne doit jamais considérer une contrainte comme garantie simplement parce qu'elle était vraie lors de l'initialisation.

Les mutations, alias, appels de fonctions et écritures indirectes doivent être pris en compte dans l'analyse.

---

# 3. Analyse numérique et relationnelle dans le Sema

Les bornes déclarées explicitement ne constituent qu'une partie du système.

Le compilateur doit également être capable de déduire des propriétés numériques sans que le développeur ait besoin de les déclarer.

Cette analyse doit être intégrée au Sema et exploitable par les autres étapes du compilateur.

## 3.1. Analyse par intervalles

Chaque expression peut être associée à un intervalle connu.

Exemple :

```axle
let a: i32<10..20> = getValue()
let b: i32<5..10> = getOtherValue()

let result = a + b
```

Le compilateur peut déduire :

```axle
result: i32<15..30>
```

Autres exemples :

| Expression | Intervalle déduit |
|---|---|
| `[10..20] + [5..10]` | `[15..30]` |
| `[10..20] - [5..10]` | `[0..15]` |
| `[2..4] * [3..5]` | `[6..20]` |
| `[100..200] / [2..4]` | `[25..100]` |
| `[0..100] + 10` | `[10..110]` |

Les calculs doivent respecter les règles de l'arithmétique entière ou flottante du langage.

Le compilateur doit notamment tenir compte des débordements, divisions par zéro et opérations dont les résultats ne peuvent pas être représentés dans le type sous-jacent.

## 3.2. Analyse des conditions

Les conditions doivent affiner les intervalles connus.

```axle
fn process(value: i32<0..100>) {
    if value > 50 {
        // value: i32<51..100>
    } else {
        // value: i32<0..50>
    }
}
```

Autre exemple :

```axle
if value >= 10 && value <= 20 {
    // value: i32<10..20>
}
```

Ces garanties sont locales à la branche et doivent être invalidées ou réévaluées lorsque les valeurs peuvent être modifiées.

## 3.3. Analyse des congruences et multiples

Les intervalles ne suffisent pas à représenter toutes les propriétés numériques.

Le Sema doit également pouvoir connaître les propriétés de divisibilité.

Exemple :

```axle
let value: i32<multiple_of(8)>
```

Cette propriété signifie que la valeur est divisible par 8.

Autres propriétés :

```axle
i32<multiple_of(2)>  // Toujours pair
i32<multiple_of(4)>
i32<multiple_of(16)>
```

Exemples de propagation :

```axle
let a: i32<multiple_of(8)>
let b = a / 2
```

Le compilateur peut déduire :

```axle
b: i32<multiple_of(4)>
```

Autre exemple :

```axle
let a: i32<multiple_of(4)>
let b: i32<multiple_of(8)>

let result = a + b
```

Résultat :

```axle
result: i32<multiple_of(4)>
```

L'analyse doit également exploiter les propriétés de parité, les masques binaires et les opérations bitwise.

La syntaxe `multiple_of(...)` est une proposition de notation pour exprimer cette propriété. Elle peut être adaptée à la syntaxe définitive des contraintes Axle.

## 3.4. Propriétés relationnelles

Le Sema ne doit pas uniquement analyser chaque variable indépendamment.

Il doit pouvoir conserver certaines relations entre plusieurs valeurs.

Exemple :

```axle
let width: usize
let height: usize

let index = y * width + x
```

Si le compilateur connaît :

```axle
0 <= x < width
0 <= y < height
```

il peut prouver que :

```axle
index < width * height
```

Sous réserve que le calcul lui-même ne déborde pas.

Cette information permet notamment de prouver la validité d'un accès mémoire.

Les propriétés intéressantes comprennent :

- Égalité et inégalité entre variables.
- Relations d'ordre.
- Relations affines.
- Comparaisons avec des constantes.
- Dépendances entre dimensions et indices.
- Relations entre une variable et un compteur de boucle.

## 3.5. Domaines d'analyse recommandés

L'analyse numérique peut progressivement combiner plusieurs domaines abstraits :

| Domaine | Utilité |
|---|---|
| Intervalles | Minima et maxima |
| Congruences | Multiples, parité, divisibilité |
| Relations affines | Relations entre variables |
| Constantes | Propagation des constantes |
| Propriétés bitwise | Alignement et masques |
| Induction | Invariants de boucles |

Il n'est pas nécessaire de commencer par un solveur SMT complet.

Une combinaison d'intervalles, de congruences et de relations affines apporte déjà une grande partie des bénéfices recherchés.

---

# 4. Propagation des garanties entre fonctions

Les propriétés numériques doivent pouvoir traverser les frontières des fonctions.

Sans cela, les optimisations restent limitées au corps d'une seule fonction.

## 4.1. Paramètres contraints

```axle
fn calculate(value: i32<0..100>) -> i32<0..200> {
    return value * 2
}
```

Le compilateur connaît les garanties à l'entrée et peut en déduire celles de la sortie.

## 4.2. Fonctions avec paramètres non contraints

```axle
fn calculate(value: i32) -> i32 {
    return value * 2
}
```

Si une fonction appelle `calculate` avec une valeur dont l'intervalle est connu, le compilateur peut exploiter cette information lors de l'analyse du call site.

## 4.3. Résumés de fonctions

Pour les fonctions compilées séparément, le compilateur doit pouvoir conserver des informations exploitables.

Exemple conceptuel :

```axle
fn calculate(value: i32<0..100>) -> i32<0..200>
```

Le résumé de fonction peut contenir :

- Les contraintes des paramètres.
- Les contraintes du résultat.
- Les relations entre paramètres et résultat.
- Les effets et mutations pertinents.
- Les conditions nécessaires pour garantir le résultat.

Ces informations doivent pouvoir être sérialisées dans les métadonnées des modules ou bibliothèques.

Cela permet au compilateur d'exploiter les garanties même sans disposer du corps source de la fonction.

## 4.4. Contrats

Les mécanismes `requires` et `ensures`, s'ils sont retenus dans Axle, peuvent compléter les garanties exprimées par les types.

Exemple :

```axle
fn divide(a: i32, b: i32) -> i32
    requires b != 0
{
    return a / b
}
```

Un contrat doit être considéré comme une garantie vérifiable, et non comme une simple indication destinée au développeur.

Le compilateur doit distinguer les propriétés prouvées, celles garanties par contrat et celles qui restent inconnues.

---

# 5. Bornes et ranges dans les boucles `for`

Les boucles constituent un terrain particulièrement intéressant pour exploiter les informations numériques.

## 5.1. Syntaxe de base

```axle
for i in 0..100 {
    process(i)
}
```

La variable `i` possède un intervalle connu pendant l'itération.

Avec un pas explicite :

```axle
for i in 0..100 step 2 {
    process(i)
}
```

Boucle décroissante :

```axle
for i in 100..0 step -1 {
    process(i)
}
```

Les règles exactes de la borne finale doivent être définies sans ambiguïté.

Recommandation : conserver la convention des ranges semi-ouverts, avec une borne de fin exclue.

Ainsi :

```axle
for i in 0..100
```

parcourt les valeurs de 0 à 99.

Et :

```axle
for i in 100..0 step -1
```

parcourt les valeurs de 100 à 1.

Le pas doit être non nul. Un pas négatif doit être compatible avec le sens de progression de la boucle.

## 5.2. Inférence de l'intervalle

Le compilateur doit connaître les propriétés de la variable d'itération.

```axle
for i in 0..100 {
    // i: i32<0..99>
}
```

Avec un pas de 2 :

```axle
for i in 0..100 step 2 {
    // i: i32<0..98>
    // i est toujours pair
}
```

Avec un pas de 4 :

```axle
for i in 0..100 step 4 {
    // i: i32<0..96>
    // i est multiple de 4
}
```

Le type numérique concret de l'indice doit être choisi selon les règles de typage et de résolution des littéraux d'Axle.

L'important est que le Sema connaisse les garanties effectives de la variable.

## 5.3. Inférence du nombre d'itérations

Les informations disponibles permettent également de calculer le nombre d'itérations lorsque les bornes et le pas sont connus.

Exemple :

```axle
for i in 0..100 step 2 {
    process(i)
}
```

Nombre d'itérations : 50.

Cette information peut servir à :

- Dérouler de petites boucles.
- Estimer le coût d'une boucle.
- Optimiser les allocations.
- Dimensionner des buffers.
- Simplifier les calculs.
- Préparer des transformations vectorielles.

## 5.4. Vérifications et élision des bounds checks

Exemple :

```axle
let data: [i32; 100]

for i in 0..100 {
    process(data[i])
}
```

Le Sema peut prouver que `i` reste dans les limites du tableau.

Le Codegen peut donc supprimer le bounds check à chaque accès.

Même principe :

```axle
for i in 0..100 step 2 {
    process(data[i])
}
```

L'index est toujours compris entre 0 et 98.

Aucune vérification supplémentaire n'est nécessaire si les garanties sur la taille du tableau sont elles-mêmes prouvées.

## 5.5. Invariants de boucle

Le Sema doit être capable de déterminer certaines propriétés qui restent vraies pendant toutes les itérations.

Exemple :

```axle
for i in 0..width {
    let index = y * width + i
    process(data[index])
}
```

Si :

```axle
0 <= y < height
```

et que `data` possède exactement `width * height` éléments, le compilateur peut prouver que l'accès est valide.

Les invariants doivent être propagés à travers les itérations, en tenant compte des mutations et des éventuels effets des appels.

## 5.6. Optimisations supplémentaires

Les informations des boucles peuvent débloquer :

- Suppression de bounds checks.
- Détection des boucles sans débordement.
- Simplification des conditions.
- Loop unrolling.
- Loop interchange.
- Loop fusion.
- Vectorisation SIMD.
- Optimisation des accès mémoire.
- Détection de parcours contigus.
- Estimation du nombre d'itérations.

Attention : connaître le range d'une boucle ne suffit pas à prouver qu'elle est vectorisable.

Le compilateur doit également analyser les dépendances mémoire, les alias et les effets des opérations exécutées dans le corps de la boucle.

---

# 6. Boucles multidimensionnelles

Axle doit pouvoir exprimer une itération multidimensionnelle sans obliger le développeur à écrire plusieurs boucles imbriquées.

## 6.1. Syntaxe

```axle
for (x, y) in (0..width, 0..height) {
    process(data[y * width + x])
}
```

En trois dimensions :

```axle
for (x, y, z) in (0..width, 0..height, 0..depth) {
    process(data[z * width * height + y * width + x])
}
```

Le principe est celui du produit cartésien des ranges.

Toutes les combinaisons possibles des coordonnées sont parcourues.

## 6.2. Équivalent conceptuel

La boucle :

```axle
for (x, y) in (0..width, 0..height) {
    process(x, y)
}
```

équivaut conceptuellement à :

```axle
for y in 0..height {
    for x in 0..width {
        process(x, y)
    }
}
```

La syntaxe multidimensionnelle évite de multiplier les niveaux d'indentation et donne au compilateur une représentation explicite des dimensions de l'itération.

## 6.3. Ordre de parcours

L'ordre doit être défini par le langage, pas laissé à l'implémentation.

Pour un stockage row-major :

- `x` représente la colonne.
- `y` représente la ligne.
- `x` varie le plus rapidement.
- `y` varie après l'épuisement de `x`.

Ainsi :

```axle
for (x, y) in (0..width, 0..height)
```

est équivalent à une boucle `y` externe et `x` interne.

C'est cohérent avec l'accès mémoire :

```axle
data[y * width + x]
```

Le dernier axe de stockage doit être le plus contigu.

Pour un parcours en trois dimensions :

```axle
data[z * width * height + y * width + x]
```

`x` varie le plus rapidement, puis `y`, puis `z`.

## 6.4. Pas indépendants par dimension

Chaque dimension doit pouvoir définir son propre pas.

Exemple :

```axle
for (x, y) in (
    0..width step 2,
    0..height step 4
) {
    process(x, y)
}
```

Cela permet de parcourir une grille avec un échantillonnage différent selon chaque axe.

Le compilateur peut déduire les intervalles et les propriétés de divisibilité de chaque coordonnée.

## 6.5. Inférence des indices

Pour :

```axle
for (x, y) in (0..width, 0..height) {
    process(data[y * width + x])
}
```

Le Sema connaît :

```axle
0 <= x < width
0 <= y < height
```

Il peut ensuite utiliser ces relations pour prouver la validité des accès.

Cette analyse doit être suffisamment relationnelle pour comprendre que les indices dépendent des dimensions de la structure, et pas simplement de constantes indépendantes.

## 6.6. Optimisations multidimensionnelles

Les boucles multidimensionnelles donnent au compilateur davantage de visibilité sur la structure du parcours.

Optimisations possibles :

- Loop interchange.
- Tiling / blocking.
- Cache locality.
- SIMD sur l'axe contigu.
- Unrolling.
- Fusion de boucles.
- Réorganisation du parcours.
- Pré-calcul des strides.
- Élimination de calculs d'index redondants.
- Parallélisation lorsque les dépendances le permettent.

Le compilateur doit respecter l'ordre observable des opérations et les dépendances mémoire.

Une transformation ne doit pas modifier la sémantique du programme.

---

# 7. Types Vector, Matrix et Tensor

L'itération multidimensionnelle devient encore plus intéressante lorsqu'elle peut s'appliquer directement à des structures qui exposent leurs dimensions.

Axle devrait proposer une famille de types numériques multidimensionnels.

## 7.1. Vector

Un vecteur représente une collection à une dimension.

Exemples :

```axle
Vector<f32, 3>
Vector<i32, 1024>
Vector<f64, 16>
```

Le paramètre dimensionnel est connu à la compilation.

Un vecteur dynamique peut également être représenté avec une dimension déterminée à l'exécution, selon la conception retenue pour les conteneurs Axle.

## 7.2. Matrix

Une matrice représente une collection à deux dimensions.

Syntaxe proposée :

```axle
Matrix<f32, 4, 4>
Matrix<i32, 1024, 1024>
Matrix<f64, 3, 5>
```

Les paramètres représentent :

```axle
Matrix<T, ROWS, COLS>
```

Les dimensions statiques permettent au compilateur de connaître la taille de la structure et de vérifier certaines opérations à la compilation.

Exemple :

```axle
let matrix: Matrix<f32, 3, 3>
```

Pour une matrice dynamique, les dimensions sont déterminées à l'exécution :

```axle
let matrix = Matrix<f32>(width, height)
```

La représentation statique et la représentation dynamique doivent être cohérentes dans leur API.

Il faut éviter de créer deux concepts incompatibles simplement parce que les dimensions ne sont pas connues au même moment.

## 7.3. Initialisation

Exemple avec dimensions statiques :

```axle
let matrix = Matrix<f32, 3, 3>([
    [1.0, 2.0, 3.0],
    [4.0, 5.0, 6.0],
    [7.0, 8.0, 9.0]
])
```

Exemple dynamique :

```axle
let matrix = Matrix<f32>(width, height)
```

Les règles d'initialisation doivent garantir que le stockage correspond aux dimensions annoncées.

## 7.4. Accès aux éléments

Convention recommandée pour Axle : utiliser des coordonnées géométriques.

```axle
matrix[x, y]
```

Avec :

- `x` : colonne.
- `y` : ligne.

Pour un stockage row-major :

```axle
offset = y * width + x
```

Cette convention est cohérente avec les images, les textures, les grilles et les voxels.

Il ne faut pas mélanger cette convention avec une convention mathématique où l'on écrit systématiquement `[row, column]`.

La documentation doit être explicite sur ce point.

## 7.5. Itération directe sur une matrice

La syntaxe multidimensionnelle doit également fonctionner directement sur les structures qui exposent une itération bidimensionnelle.

```axle
for (x, y) in matrix {
    process(matrix[x, y])
}
```

Le compilateur connaît alors :

- Les dimensions de la matrice.
- Les limites de chaque coordonnée.
- Le layout mémoire.
- Les strides.
- L'ordre de parcours.

Pour une matrice statique :

```axle
let matrix: Matrix<f32, 4, 4>

for (x, y) in matrix {
    // x: 0..4
    // y: 0..4
}
```

Le compilateur peut déterminer exactement le nombre d'itérations.

Pour une matrice dynamique, les limites sont connues à l'exécution, mais les mêmes garanties peuvent être exploitées après analyse.

## 7.6. MatrixView

Il est important de ne pas limiter les matrices aux blocs mémoire contigus.

Il faut prévoir un type de vue non propriétaire :

```axle
MatrixView<f32>
```

Exemple :

```axle
let view = matrix.view(100..500, 200..600)

for (x, y) in view {
    process(view[x, y])
}
```

Une vue doit pouvoir représenter :

- Une sous-matrice.
- Une tranche.
- Une transposition.
- Un stockage non contigu.
- Des strides personnalisés.

Une vue doit conserver les informations nécessaires pour accéder correctement aux données :

- Pointeur de base.
- Dimensions.
- Strides.
- Garanties de durée de vie et d'accès mémoire.

Il ne faut pas supposer qu'une matrice est toujours contiguë simplement parce qu'elle possède deux dimensions.

## 7.7. Tensor

Le même principe peut être étendu aux tenseurs.

Exemples :

```axle
Tensor<f32, 3, 4, 5>
Tensor<f32, 128, 128, 64>
```

Une itération tridimensionnelle :

```axle
for (x, y, z) in tensor {
    process(tensor[x, y, z])
}
```

L'API et le fonctionnement des dimensions doivent rester cohérents avec `Vector` et `Matrix`.

Il n'est pas nécessaire de développer immédiatement toutes les opérations mathématiques sur les tenseurs.

---

# 8. Vérifications et garanties mémoire

Les informations numériques doivent pouvoir contribuer à la sécurité mémoire.

Exemple :

```axle
let matrix: Matrix<f32, 100, 100>

for (x, y) in matrix {
    matrix[x, y] = 1.0
}
```

Le compilateur connaît les dimensions et les bornes des indices.

Il peut donc prouver la validité des accès.

Autres exemples :

```axle
let width: usize<1..>
let height: usize<1..>

let size = width * height
```

Le Sema sait que les dimensions sont strictement positives.

Il peut exploiter cette propriété pour simplifier les vérifications qui dépendent de ces dimensions.

Cependant, il ne peut pas supposer que `width * height` est toujours représentable dans `usize`.

Les opérations de calcul de taille doivent conserver leurs garanties d'absence de débordement.

Les optimisations mémoire doivent toujours tenir compte :

- Des alias.
- Des mutations indirectes.
- Des vues.
- Des strides.
- Des accès concurrents.
- Des appels de fonctions ayant des effets.

Une borne numérique ne constitue pas à elle seule une preuve d'absence de conflit mémoire.

---

# 9. Architecture du compilateur

Ces fonctionnalités doivent être conçues comme un ensemble cohérent, et non comme plusieurs optimisations isolées.

## 9.1. Type System

Responsabilités :

- Représentation des types à bornes.
- Validation des contraintes.
- Compatibilité entre types primitifs et types contraints.
- Vérification des affectations.
- Résolution des dimensions statiques.
- Représentation des propriétés numériques déclarées.

Exemple :

```axle
i32<0..100>
```

Le système de types connaît la contrainte.

## 9.2. Sema — Numeric / Relational Analysis

Responsabilités :

- Propagation des intervalles.
- Analyse des congruences.
- Propagation des constantes.
- Analyse des conditions.
- Relations entre variables.
- Détection des débordements possibles.
- Analyse des invariants de boucles.
- Analyse des dimensions et indices.
- Résumés de fonctions.
- Élimination des vérifications prouvées inutiles.

Le Sema doit fournir des informations structurées aux autres parties du compilateur.

## 9.3. Sema — Loop Analysis

Responsabilités :

- Analyse des ranges.
- Analyse des pas.
- Inférence des intervalles des indices.
- Calcul du nombre d'itérations.
- Détection des invariants.
- Détection des accès mémoire sûrs.
- Analyse des dépendances.
- Identification des axes contigus.

Les boucles multidimensionnelles doivent disposer d'une représentation explicite dans le HIR ou une représentation intermédiaire adaptée.

Il ne faut pas uniquement les transformer prématurément en boucles imbriquées en perdant les informations sur leur structure multidimensionnelle.

## 9.4. Codegen

Responsabilités :

- Génération des checks runtime nécessaires.
- Suppression des checks prouvés inutiles.
- Exploitation des constantes et intervalles.
- Génération des boucles.
- Vectorisation.
- Unrolling.
- Optimisations mémoire.
- Exploitation des dimensions statiques.

Le Codegen ne doit pas réimplémenter sa propre logique d'analyse numérique.

Il consomme les garanties produites par le Sema.

---

# 10. Exemples globaux

## Exemple A — Type contraint et propagation

```axle
fn calculate(value: i32<0..100>) -> i32<0..200> {
    return value * 2
}

fn main() {
    let value: i32<10..50> = getValue()
    let result = calculate(value)

    // result: i32<20..100>
}
```

La propriété du paramètre est propagée au résultat.

## Exemple B — Bounds checks supprimés

```axle
fn process(data: [i32; 100]) {
    for i in 0..100 {
        processValue(data[i])
    }
}
```

Le Sema prouve que chaque accès est valide.

Le Codegen n'a pas besoin de générer un bounds check à chaque itération.

## Exemple C — Divisibilité et alignement

```axle
fn process(size: usize<multiple_of(16)>) {
    let half = size / 2

    // half est multiple de 8
}
```

Le compilateur peut exploiter les garanties de divisibilité pour certaines optimisations.

Une propriété de divisibilité ne doit cependant pas être confondue automatiquement avec une garantie d'alignement d'un pointeur.

## Exemple D — Parcours d'image

```axle
fn invert(image: Matrix<u8, 1920, 1080>) {
    for (x, y) in image {
        image[x, y] = 255 - image[x, y]
    }
}
```

Le compilateur connaît les dimensions, les limites des indices et l'ordre de parcours.

Il peut envisager une vectorisation sur l'axe `x`, qui est contigu en row-major.

## Exemple E — Parcours 3D

```axle
fn processVolume(
    volume: Tensor<f32, 128, 128, 64>
) {
    for (x, y, z) in volume {
        process(volume[x, y, z])
    }
}
```

Le nombre total d'itérations est connu à la compilation.

Les indices sont bornés et le layout permet de déterminer les strides.

## Exemple F — Parcours avec échantillonnage

```axle
for (x, y) in (
    0..width step 2,
    0..height step 2
) {
    process(data[y * width + x])
}
```

Le parcours saute une coordonnée sur deux dans les deux dimensions.

Le Sema connaît les propriétés de parité et les intervalles des indices.

---

# 11. Ordre d'implémentation recommandé

Il faut éviter de développer simultanément tous les domaines d'analyse et toutes les structures multidimensionnelles.

Une progression incrémentale permettra de valider chaque couche.

## Phase 1 — Range Types

- Syntaxe des bornes dans les types primitifs.
- Validation des bornes.
- Vérification des constantes.
- Vérifications runtime.
- Propagation simple des intervalles.
- Élimination des checks redondants.

**Résultat attendu :** les types numériques peuvent exprimer et garantir des intervalles.

## Phase 2 — Numeric Analysis

- Intervalles sur les opérations arithmétiques.
- Raffinement des intervalles dans les branches.
- Gestion des mutations.
- Gestion des débordements.
- Congruences et multiples.
- Propriétés de parité.
- Premières relations entre variables.

**Résultat attendu :** le compilateur déduit des propriétés numériques sans annotations systématiques.

## Phase 3 — Interprocedural Analysis

- Résumés de fonctions.
- Propagation des garanties entre appels.
- Métadonnées intermodules.
- Exploitation des contrats.
- Gestion des garanties invalidées par les effets et mutations.

**Résultat attendu :** les propriétés ne s'arrêtent plus aux frontières des fonctions.

## Phase 4 — Loop Analysis

- Ranges dans `for`.
- Pas positifs et négatifs.
- Inférence des intervalles des indices.
- Congruences des indices.
- Calcul du nombre d'itérations.
- Invariants de boucles.
- Suppression des bounds checks.
- Premières optimisations de boucles.

**Résultat attendu :** le Sema comprend réellement les propriétés numériques des boucles.

## Phase 5 — Multidimensional For

- Produit cartésien de ranges.
- Plusieurs dimensions.
- Pas indépendants.
- Ordre de parcours déterministe.
- Représentation multidimensionnelle dans le HIR.
- Analyse des indices et des strides.

**Résultat attendu :** les boucles multidimensionnelles sont natives et optimisables.

## Phase 6 — Multidimensional Types

- `Vector<T, N>`.
- `Matrix<T, ROWS, COLS>`.
- Dimensions statiques et dynamiques.
- Accès indexés.
- Itération native.
- `MatrixView<T>`.
- Support des strides.
- Premières opérations dimensionnellement sûres.

**Résultat attendu :** les structures multidimensionnelles exposent leurs propriétés au compilateur.

## Phase 7 — Advanced Optimizations

- Loop interchange.
- Loop tiling.
- Loop fusion.
- SIMD.
- Unrolling.
- Optimisation des accès mémoire.
- Optimisation des matrices et tenseurs.
- Parallélisation lorsque les dépendances le permettent.

**Résultat attendu :** le compilateur exploite les garanties numériques pour produire du code plus performant.

---

# 12. Règles de conception à préserver

Ces fonctionnalités doivent respecter plusieurs principes fondamentaux.

### 1. Pas de coût runtime inutile

Une garantie prouvée statiquement ne doit pas générer de vérification runtime.

### 2. Pas de garantie inventée

Une propriété inconnue ne doit jamais être considérée comme vraie simplement parce qu'elle est probable.

### 3. Pas de duplication de logique

Le Type System, le Sema et le Codegen doivent partager une représentation cohérente des garanties.

### 4. Prendre les effets au sérieux

Une mutation, un alias ou un appel de fonction peuvent invalider une propriété précédemment connue.

### 5. Déterminisme

L'ordre de parcours des boucles multidimensionnelles doit être défini par le langage.

### 6. Pas de complexité cachée

Les optimisations ne doivent jamais modifier silencieusement la sémantique observable du programme.

### 7. Dimensions statiques et dynamiques compatibles

Les deux doivent partager une API cohérente, sans créer une multiplication inutile de types.

### 8. Pas de vectorisation aveugle

Les bornes et les pas fournissent des informations utiles, mais les dépendances mémoire et les effets doivent également être analysés.

---

# 13. Vision finale

L'objectif est de faire des informations numériques un élément central de l'analyse du compilateur Axle.

Un développeur doit pouvoir exprimer simplement :

```axle
struct Image {
    pub width: usize<1..>
    pub height: usize<1..>
    pub pixels: Matrix<u8>
}
```

Puis écrire :

```axle
for (x, y) in image.pixels {
    image.pixels[x, y] = transform(image.pixels[x, y])
}
```

Sans devoir gérer manuellement chaque vérification de bornes, chaque calcul d'index ou chaque détail du parcours mémoire.

Le compilateur doit être capable de comprendre :

- Quelles valeurs peuvent exister.
- Quelles valeurs ne peuvent pas exister.
- Quelles propriétés découlent des opérations.
- Quelles propriétés sont garanties par les fonctions.
- Quelles valeurs sont possibles dans chaque branche.
- Comment évoluent les indices dans une boucle.
- Comment les dimensions structurent un parcours mémoire.
- Quelles vérifications sont réellement nécessaires.
- Quelles transformations sont sûres.

**Le résultat recherché :** un langage dans lequel les garanties exprimées par le programme deviennent directement exploitables par le compilateur, autant pour la sécurité que pour les performances.

Les ranges ne sont donc pas seulement une fonctionnalité de typage. Ils constituent la première couche d'un véritable système d'analyse numérique et relationnelle, capable d'alimenter les optimisations du compilateur à tous les niveaux.