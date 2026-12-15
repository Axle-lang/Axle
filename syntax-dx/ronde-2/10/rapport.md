> **Correction (2026-12-15).** `Eq`, `Hashable` et `Closeable` **existent** : ils sont déclarés dans
> `crates/4-runtime/axle_runtime/axle/lang.axle` (L49, L65, L76). Les entrées de ce rapport qui les
> disent absentes ont cherché dans `crates/5-stdlib` seulement. Les autres constats restent à vérifier.

# Audit de cohérence des dix programmes cibles (syntax-dx)

> Date : 2026-12-15. Périmètre : `syntax-dx/scratchpads/01…10` (dont `08_outil_cli_projet/`), `syntax-dx/SYNTHESE.md`, `.claude/audit/decisions/README.md`, et `crates/5-stdlib/axle_stdlib/axle/` (+ `prelude.toml`, `crates/4-runtime/axle_runtime/axle/lang.axle`).
> Aucune modification du dépôt, aucun cargo, aucun git. Scripts de comptage : `/tmp/claude-1000/s/765837966066/scratchpad/round2/10/g1.sh`, `g2.sh`, `g3.sh`.

## 0. Méthode et limites

- **Lecture intégrale** : 01, 02, 03, 04. **Lecture des déclarations et en-têtes** : 05, 06, 07, 08, 09, 10. **Comptage `grep` exhaustif** sur les dix programmes pour chaque thème. Pour 05-07, 09, 10, les contre-exemples viennent des comptages : une incohérence absente de ce rapport n'est pas prouvée absente de ces fichiers.
- `SYNTHESE` = `syntax-dx/SYNTHESE.md` ; `Rn` = §2 ; `Qn` = §7 bis.
- Un nom de stdlib est « absent » s'il n'a aucune déclaration (`class|struct|trait|enum|exception|fn`) ni méthode dans `axle/`.

## 1. Les huit incohérences les plus graves

| # | Incohérence | Preuves (fichier:ligne) | Gravité |
|---|---|---|---|
| 1 | **`await async f(x)` contre `await f(x)`.** SYNTHESE (Q3, R5) écrit `await f(x)` et réserve `async` aux coroutines stockées. Aucun `await f(x)` sur une `async fn` ; **47** `await async f(x)`, tous dans 07. Q3 contredit sa propre règle : son exemple est `await async f(x) within d …`. | 07 L536-537, L554, L608, L632, L659, L1042, L1118 ; SYNTHESE L330 | Haute |
| 2 | **`own` au site d'appel : gardé ou retiré ?** SYNTHESE §3 (L249) : « gardé ». Registre (`decisions/README.md`, ligne « The word of ownership ») : « the `own x` marker at the call site is removed », statut *settled* (`features.md` §484 pour la forme que le parseur accepte encore). Programmes : **51**. | SYNTHESE L249 ; 02 (12), 03 (11), 10 (9), 04 (7), 07 (7), 06 (6), 01, 05 (1 chacun) | Haute |
| 3 | **`parks` : R6/Q4 ne sont pas la pratique.** R6 : déclaré aux frontières, inféré dans un module. Q4 : `main` hérite, `async fn` ne parque pas. Programmes : **27 fonctions privées** déclarent `parks`, **29 `async fn` sur 34** le déclarent, **3 `main`** le déclarent. | 02 L271, L319, L336, L461 ; 03 L533 ; 04 L541 ; 07 L581, L692, L1083 | Haute |
| 4 | **Paramètre de constructeur non-`pub` lu comme champ.** Q9 : il « n'est pas un champ », visible seulement dans les initialiseurs et `constructor { }` (**0** occurrence). Programmes : `self.x` sur ces paramètres, partout. | 03 L103→L111 (`self.reader`), L124→L133 (`self.lines`), L291→L301 (`self.source`) ; 04 L206→L209 (`self.stream`), L377→L384 (`self.masterGain`), L418→L423 (`self.descriptor`) | Haute |
| 5 | **Entier vers flottant : quatre écritures.** R2 (L62) : `x as f64`. Programmes : `as f64` (01 L243, 03 L337, 10 L247), `f32::exact(i)` (04 L333, L374, L570), `f64::exact(n)` (09 L636, 10 L338), `.toF64()` (09 L333, L341). | voir §9 | Haute |
| 6 | **Exceptions : cinq formes de déclaration, deux de construction.** Déclarations sans corps (07 L83-109, 9 cas), corps vide `{ }` (06 L52-69, 5 cas), `extends Base` sans args (01 L36-61). Construction : `throw new X(…)` (**51** : 07 24, 08 27) contre `throw X(…)` (**71** : 01-06, 09, 10). | §6 | Moyenne-haute |
| 7 | **Noms de stdlib non marqués `(proposé)` et absents.** `Instant`, `Date`, `Duration` (types) ; `TimeoutError` (le prelude a `TimeoutException`) ; `Closeable` déclaré seulement dans le runtime et importé de deux chemins ; `.toLower()`, `.padEnd()`, `.toArray()`, `T::typeName()`, `Instant::now()`, `argOption()`. Les programmes ne compileraient pas, et la marque `(proposé)` est posée de façon inégale. | Annexe A (26 entrées) | Haute |
| 8 | **Le temps : `Duration` ou entier nu.** SYNTHESE §4 : « Duration typé retenu sans débat ». Programmes : `nowMillis : i64` (10, 6 signatures), `now : i64` et `at : i64` (03), `STALE_AFTER_SECONDS : i64` (03 L22). La stdlib prend `sleep(ms : i64)` (`sys/sys.axle:138`, `concurrent/concurrent.axle:41`) alors que 03 L442 passe un `Duration`. | 10 L366, L385, L425, L440, L460, L523 ; 03 L22, L442 | Moyenne |

Hors top 8, à noter : **`Hash` contre `Hashable`** (`@derive(Eq, Hash)` : 01 L29, 05 L122, 07 L123, `priority.axle` L9 ; `implements Eq, Hashable` : 10 L96, `K : Hashable + Eq` : 10 L125).

---

## 2. Thème 1 : écriture de `parks` et de la suspension

**SYNTHESE dit.** R6 (L146) : `fn read(path : string) : Bytes ! IoError, parks`, déclaré aux frontières (`pub`, `extern`, trait), inféré dans un module. Q4 (L331) : `main` hérite ; une implémentation peut déclarer moins que son trait ; `async fn` ne parque pas.

**Occurrences de `parks` hors commentaires** : 02 (9), 03 (7), 04 (8), 07 (30), 10 (5), 01/05/06/09 (0).

| Forme | Occurrences | Exemples |
|---|---|---|
| `! parks` seul | 14 | 02 L461 (`main`), 07 L476, L1011 |
| `! E1, E2, parks` (parks en dernier) | ≈ 40 | 02 L416 ; 07 L553, L892 ; 10 L754, L851 |
| Déclaration de trait (`;`) | 5 | 02 L331 ; 03 L99 ; 04 L414 ; 07 L603, L621, L626 |
| `parks` avant une autre clause | 0 | (03 L3 : commentaire) |

**Constat.** La queue `, parks` est toujours en dernier : cohérent. C'est la *présence* de `parks` qui diverge.

| Cas | Programmes | Règle | Écart |
|---|---|---|---|
| `async fn` avec `parks` | 29 sur 34 | Q4 : non | 02 L336 ; 07 L581, L692, L1083 |
| `async fn` sans `parks` | 5 | Q4 : oui | 03 L439 `heartbeat` fait `await Async::sleep` sans `parks` ; 07 L647, L1109, L1171 |
| `fn` privée avec `parks` | 27 | R6 : non (inféré) | 02 L271 `analyzeChunk`, L319 `collectReports` |
| `pub fn` avec `parks` | 30 | R6 : oui | 02 L234, L416 : conforme |
| `main` avec `parks` | 3 | Q4 : non | 02 L461, 03 L533, 04 L541 ; 01, 05-10 : non |
| Implémentation qui omet `parks` | 07 L647, L1109, L1171 ; 03 L132 | Q4 : permis | conforme |
| Erreur d'E/S | `IoError` (02 L41, L331) et `IOException` (03, 04, 07, 10) | — | 02 définit `IoError` et catch `IOException` (L240-241) |
| Dépassement de délai, erreur de canal | `InterruptedException` (02 ×5, 10 ×7) ; Q5 (L332) écrit `Interrupted` | — | Q5 utilise un nom qui n'existe pas |

**Forme canonique.** `parks` seulement sur une fonction **synchrone** qui bloque une tâche (Q4) : retirer les 29 `async fn` ; `pub`/`extern`/trait : déclaré ; interne : inféré, donc retirer les 27 privées et les 3 `main`. Liste : `! E1, E2, parks`, `parks` en dernier ; une famille nommée (Q5) au-delà de trois noms (07 L892 en a cinq).

---

## 3. Thème 2 : formes d'attente et de démarrage

| Forme | Occurrences | Lieux | SYNTHESE |
|---|---|---|---|
| `await async f(x)` | **47** (07) | 07 L536-537, L554, L608-609, L632, L659, L1042, L1056, L1118 | Non (Q3 l'écrit mais dit l'inverse) |
| `await f(x)` sur `async fn` | **0** | — | Oui (Q3) |
| `await h` (variable) | 5 | 02 L337 (`blocking`) ; 03 L442 ; 07 L478, L1325, L1326 | Oui |
| `await h within d` | 13 | 02 L441, L632, L657 ; 03 L476 ; 04 L483 ; 07 L704 ; 10 L867, L1062 | Oui |
| `await async f(x) within d` | 3 | 07 L554, L898, L930 | Q3 seulement |
| `await all(hs) within d` | 4 | 02 L440, L651 ; 03 L473 ; 07 L1073 | Oui (Q1) |
| `await all(hs)` sans délai, typé `i32[]` | 1 | 10 L864 | Oui (Q1 : `T[]`) |
| `await blocking f(x)` | 1 | 02 L337 | **Non** |
| `spawn f(x)` | 12 | 02 L431, L437, L630, L649 ; 03 L458, L467 ; 07 L451, L1315 ; 10 L858, L862, L1055 | Oui |
| `thread f(x)` | 3 | 02 L450 ; 04 L465 ; 07 L1153 | Oui |
| `async f(x)` stocké | 7 | 02 L427, L656 ; 03 L460 ; 07 L703, L1316, L1351, L1370 | Oui |
| `detach spawn f(x)` | 1 | 02 L433 | **Non** (R5 : `detach h`) |
| `detach h;` | 1 | 03 L475 | Oui |
| `detach async m(x)` | 2 | 07 L683, L1022 | **Non** |
| `Thread` classe, `.join()`, `Thread::run/create` | 0 | — | Supprimés (R5) |

**Remarques.** `await all(hs)` : Q1 dit `T[]` ; la stdlib (`concurrent/concurrent.axle:31-32`) documente `Async::all` et `await all futures` : R5 (L137) dit que `Async::all` disparaît. Délai : `within` partout ; le `catch` après `within` a trois formes : expression `within d catch e => null;` (02 L443), bloc `within d catch e : TimeoutError { … }` (02 L480), expression typée `await async h … catch e : HttpFailure => e` (07 L864).

**Forme canonique.** Démarrer : `spawn f(x)`, `thread f(x)`, `async f(x)` seulement pour stocker. Un appel direct d'`async fn` s'écrit `await f(x)` : 47 réécritures dans 07. Consommer : `await h`, `await h within d`, `await all(hs)`, et **un seul** `detach` sur un handle (`let h = spawn …; detach h;`, réécrire 02 L433, 07 L683, L1022). Nommer `blocking` dans R5 ou le remplacer.

---

## 4. Thème 3 : signatures

| Point | Écritures et occurrences | Verdict |
|---|---|---|
| `! E` après le type de retour | 100 % des clauses | Cohérent |
| `! E` avant le type, clause `throws` | 0 (`throws` seulement dans le nom d'un test, 02 L533) | Cohérent |
| `never` | `: never ! SyntaxError` (06 L537) ; `: never` (07 L1271) | Cohérent avec Q14 |
| Retour absent | 0 | Cohérent |
| Ordre des modificateurs | `vis static async fn` (07 L529) ; `pub static fn` (11) ; `pub async fn` (17) | Cohérent : vis → static → async |
| `unsafe` / `extern` | `unsafe fn` (04 L153, 09 L162) ; `unsafe extern "C" fn` (04 L496, L505) ; `extern "C" fn` (04 L112, L115, L509) ; bloc `extern "C" from "lib" { fn … }` (02 L330) | Deux formes d'`extern` |
| Paramètre d'ownership | `own p : T` (19) ; `mut self` ; `self` | Cohérent |
| Fonction-valeur | `fn(f64) : bool` (03 L418) ; `fn(ArrayList<Value>) : Value \| null` (06 L792) | Cohérent avec R10 |
| Lambda | `\|left, right\| …` (02 L386) ; `\|\| …` (01 L604, 02 L679) ; `(value : f64) => …` (03 L419 ; 06 L827, L838, L854, L909) | **Deux syntaxes** ; SYNTHESE ne tranche pas |
| Bornes | `<A : Account>` (01 L398) ; `<T : Comparable<T>>` (01 L423) ; `<K : Hashable + Eq, V>` (10 L125) ; `<T : Float>` (09 L162) | Cohérent ; `+` seulement en 10 |

**Forme canonique.** `vis static async fn nom<bornes>(params) : Retour ! E1, E2, parks`. Une seule syntaxe de lambda : proposition `(x : T) => expr` (03, 06), `|x| expr` retiré. `fn(A) : R` reste.

---

## 5. Thème 4 : `own`, `own struct`, `own enum`, `copy`

| Marque | Occurrences | Lieux | Note |
|---|---|---|---|
| `own struct` (déclaration) | 22 | 01 L100 ; 02 L91, L146, L154 ; 03 L59 ; 04 L76, L81 ; 05 (2) ; 09 (3) | Cohérent avec R4 |
| `own enum` | 2 | 06 L443 (`Expr`), L731 (`Value`) | R4 n'écrit pas la règle des enums récursifs (réserve 2-3) |
| `own` au site d'appel | **51** | 02 (12), 03 (11), 10 (9), 04 (7), 07 (7), 06 (6), 01, 05 (1) | Voir incohérence 2 |
| `own` sur un paramètre | 19 | 02 L271 ; 03 L342, L407 ; 04 L444, L463 | Cohérent |
| `own` sur un champ de littéral | 13 | 03 L320 (`rows: own rows`) ; 04 L173, L364, L527 ; 02 L286 (`send(own ChunkReport {`) | Réserve R4 (1) |
| `own` absent sur un littéral | 2 | 03 L618 (test), 04 L697 (test, `samples: [...]`) | Incohérent avec 04 L364 |
| `let x = own Literal {…}` | 3 | 02 L596, L609, L648 | Forme isolée |
| `copy` (mot-clé) | 7 | 03 L355 ; 06 L760, L1016 ; 09 L260, L567 ; 10 L781 | Conforme D1-bis (à vérifier 06 L760, 09 L260) |
| `.copy()` (méthode) | 1 | 05 L553 (`self.entries.copy()`) | **Deux écritures** |
| `drop x;` | 1 | 03 L411 | Conforme registre |

**Incohérences propres.** 01 L91-92 : le commentaire dit que `own struct` décide pour la pièce jointe, or `Attachment` est une `class` (L93) sans `own` ; l'`own struct` est `JournalEntry` (L100). Le registre et SYNTHESE §3 se contredisent sur le `own` d'appel (incohérence 2).

**Forme canonique.** `own` sur la **déclaration** (`own struct`, `own enum`, `own p : T`). Site d'appel : retirer (51) si le registre tient, sinon réécrire le registre et §3 : une décision avant la réécriture. Littéral : `own` obligatoire sur un champ `own` (cohérent avec 04 L364) ; les tests suivent. `copy` mot-clé seul ; `.copy()` (05 L553) à retirer.

---

## 6. Thème 5 : constructeurs primaires et exceptions

### 6.1 Constructeurs

| Forme | Occurrences | Lieux | Verdict |
|---|---|---|---|
| Primaire `class C(pub a : T, b : U)` | ≈ 69 | 01 L142, L190, L251 ; 03 L103, L124 ; 05 L233 ; 07 L198 | Cohérent avec R8 |
| Sans paramètre, corps seul | 13 | 01 L279 (`class Ledger {`) ; 01 L190-192 (`{` seul en ligne 192) | Cohérent |
| Terminé par `;`, sans corps | 2 | 10 L109, L342 (`class Entry<K, V>(pub key : K, pub value : V);`) | **Absent de SYNTHESE** |
| Paramètre non-`pub` lu (`self.x`) | ≥ 7 | 03 L111, L133, L301, L328 ; 04 L209, L384, L423 | **Contredit Q9** (incohérence 4) |
| Valeur par défaut au primaire | 3 | 07 L198 (`pub body : string = ""`), 07 L266 ; 05 L278 | Non traité |
| Délégation `this(...)` | 1 | 09 L196 (`: this(rows, columns, …)`) | Q9 la prévoit |
| `super(...)` en code | 0 (commentaires seuls : 03 L85, 05 L307) | — | Cohérent |
| `constructor { }` | **0** | — | Q9 le prévoit, jamais écrit |
| `new X(…)` | 285 | partout | Cohérent |
| `new X<T>(…)` | 51 | 10, 04 | Cohérent avec Q8 |

### 6.2 Déclarations d'exception

| Forme | Lieux | Nombre |
|---|---|---|
| A. `exception N(params) { message = "…"; }` | 02 L41, L47, L51 ; 03 L87, L91 ; 04 L104 ; 06 L43, L48 ; 09 L30-56 ; 10 L51-59 | ≈ 17 |
| B. `exception N(params) extends Base { message = … }`, base sans args | 01 L36, L41, L45, L49, L53, L57, L61 | 7 |
| C. `exception N(params) extends Base(args) { }` (corps vide) | 06 L52, L56, L60, L63, L67 | 5 |
| D. `exception N(params) extends Base(args)`, **sans corps** | 07 L83, L86, L89, L92, L95, L99, L102, L105, L109 | 9 |
| E. `pub exception` | 07 (toutes), 16 au total | 16 |

`message =` : 26 occurrences. Les formes C et D n'en écrivent pas : leur message est celui du parent (07 `HttpFailure`), ce que SYNTHESE ne dit pas (R8 parle d'un message implicite).

### 6.3 Construction

| Écriture | Occurrences | Lieux |
|---|---|---|
| `throw X(args)` | 71 | 01 L169 ; 02, 03, 04, 06, 09, 10 |
| `throw new X(args)` | 51 | 07 L555 (24) ; 08 `file_store.axle` (9), `task.axle` (3), `invocation.axle` (3), `add.axle` (3), … (27) |
| `?? throw new X(…)` | 08 | 08 `main.axle` L96 |

**Forme canonique.** Une déclaration : A, avec `message`, et C/D réécrites en `exception N(params) extends Base(args) { message = "…"; }`. Un corps vide `{ }` est refusé. Une construction : `throw X(args)` (71 contre 51 ; `new` signale une allocation, un type d'exception n'est pas alloué par l'utilisateur). Réécrire 07 et 08. Forme de classe : `class C(params) implements I { … }`, sauf `class Entry<K, V>(…);` (10) à définir ou retirer.

---

## 7. Thème 6 : motifs et casse

| Point | Occurrences | Lieux | Verdict |
|---|---|---|---|
| `null =>` dans un match sur `T \| null` | 20 | 01 L271, L411 ; 02 L350 ; 03 L247, L430, L465 ; 04 L244, L449 ; 05 L330, L600, L870 ; 06 L759, L802, L828 ; 09 L629 ; 10 L368, L391, L416, L573, L653 | Cohérent avec Q10 |
| Constante comparée en MAJUSCULES | ≥ 8 | 03 L283-285 (`CODE_*`) ; 05 L581 (`MELEE_RANGE`) ; 06 L190, L278 ; 07 L925 ; 08 `main.axle` L124, L128 ; 08 `file_store.axle` L54 | Cohérent avec R9 |
| Reste : `_ =>` | 19 : 05 (5), 06 (9), 01, 02, 03 (1 chacun), 09 (2) ; 04, 07, 10 : 0 | 01 L523 `_ => 1` | Deux écritures avec `other =>` (03 L286) |
| Variante nue pour une variante à charge | 06 L465 (`Expr::Number \| Expr::Text \| …`), 06 L740 (`Value::Number => …`) | Autorisé par Q10 ; 06 L909 écrit la même variante avec `{ value: first }` |
| `is` puis `as` | 2 | 01 L363-367 (`match account is InterestBearing` puis `(account as InterestBearing)`) ; 01 L485-486 | **Contredit Q22** |
| `match b { true => …, false => … }` | 4+ | 01 L184, L364 ; 03 L512 ; 04 L352 | Préférence du projet |
| Intervalle de caractères | 1 | 06 L320 (`'a'..='z'`) | Non traité |

**Forme canonique.** `null` est un bras ; constantes en MAJUSCULES, liaisons en minuscules ; `_` interdit sur une énumération fermée (l'exhaustivité du registre), à décider pour `T | null` et les entiers ; `is` rétrécit, `as` non.

---

## 8. Thème 7 : annotations

| Annotation | Occurrences | Lieux | Catégorie (R3) |
|---|---|---|---|
| `@derive(Eq)`, `(Eq, Hash)`, `(Eq, Hash, ToString)`, `(Eq, ToString)`, `(Clone)` | ≈ 18 | 01 L29 ; 05 L92, L122 ; 07 L123 ; 08 `priority.axle` L9 ; 03 L157 | **Absente** de R3 |
| `@inline(must)` | 9 | 03 L335 ; … | Contrat |
| `@inline(hint)` | 3 | 01 L241 ; 03 L163 | Indice |
| `@noalloc` (mot nu) | 7 | 02 L171, L183 ; 03 L334 ; 05 L72 ; 09 L161, L178 | Contrat |
| `@local let` | 1 | 03 L368 | Sur un `let`, non prévu (Q19) |
| `@vectorize(may)` | 4 | 02 L170 (sur `fn`) ; 04 L306, L316 (sur `for`) | Indice |
| `@vectorize(must)` | 4 | 02 L182 (sur `fn`) ; 04 L257, L266 (sur `for`) ; 09 L180 | Contrat |
| `@vectorize(mode: may)` | 1 | 07 L1142 (sur `for`) | **Forme clé:valeur**, unique |
| `@unroll(4)` | 2 | 02 L193 (sur `fn`) ; 04 L394 | Indice |
| `@unroll(LANES)` | 1 | 04 L394 | Constante nommée (Q19) |
| `@overflow(wrap)` / `(saturate)` | 1 / 1 | 04 L191, L343 | Contrat (R10) |
| `@repr(C)`, `@repr(C, packed)` | 3, 1 | 04 L59, L69, L488 | Forme |
| `@align(SIMD_ALIGNMENT)` | 1 | 04 L70 | Forme ; constante (Q19) |
| `@target(os: linux)`, `@target(profile: test)` | 1, 2 | 04 L110 ; 08 `session.axle` L77, L85 | Forme |
| `@link(symbol: "write")` | 2 | 04 L111, L114 | Forme |
| `@heat(cold)` | 1 | 07 L1270 | **Absente** de R3 |

**Constats.** R3 annonce « `@nom(clé: valeur)`, partout » mais ses propres exemples écrivent `@vectorize(may)`, `@inline(must)`, `@noalloc` : la grammaire contredit les exemples. Trois écritures de `@vectorize` : `(may)`, `(mode: may)` (07 L1142), et la place : sur `fn` (02 L170, L182) contre sur `for` (04, 07, 09). `@derive` (≈ 18) et `@heat` n'entrent dans aucune catégorie de R3.

**Forme canonique.** `@nom` nu ; `@nom(mot)` pour un ensemble fermé (`may`, `must`, `hint`, `wrap`, `saturate`) ; `@nom(clé: valeur)` pour un argument nommé (`symbol:`, `os:`). 07 L1142 → `@vectorize(may)`. `@derive` et `@heat` classés ou retirés. `@vectorize` sur la boucle (le contrat porte sur la boucle) : réécrire 02 L170 et L182.

---

## 9. Thème 8 : conversions

| Intention (R2) | Écriture | Lieux | Verdict |
|---|---|---|---|
| Entier vers flottant, sans perte | `as f64` | 01 L243 ; 02 L140 ; 03 L337 ; 06 L847 ; 09 L508, L516, L549 ; 10 L247 | Conforme R2 |
| Entier vers flottant | `f32::exact(i)` | 04 L333, L374, L570 | **Contredit R2** |
| Entier vers flottant | `f64::exact(n)` | 09 L636 ; 10 L338 (commentaire L332 : « doit s'arrêter ici ») | **Contredit R2** |
| Flottant | `.toF64()` | 09 L333, L341 | Absent de R2 |
| Flottant vers entier | `i64::exact(x.round())` ; `i16::clamp((…).round())` ; `i64::exact(v.trunc())` | 01 L244 ; 04 L184, L396 ; 06 L772 | Conforme R2 |
| Élargissement entier | `as i64` (19), `as i32` (6), `as u32` (1) | — | Conforme R2 |
| Réduction | `u8::exact(v)` (04 L216) ; `u16::exact(n)` (02 L678, 04 L181, L533) ; `i8::clamp(n)` (01 L456) ; `i32::from(n)` nullable (01 L461) | 8+ | Conforme R2 |
| Énumération vers entier | `self as i32` (07 L45) ; `enum X as u8` (01 L77, 02 L57, 05 L127, 10 L111) | 5 | **Absent de R2** |
| Texte vers nombre | `i32::parse`, `i64::parse`, `f64::parse` | 01 L445-450 ; 02 L215 ; 03 L250 ; 06 L267 ; 09 L615 | Conforme R2 |
| `T.from` (point) | 0 | — | Cohérent avec R1 |
| Vecteur : constructeur ou `splat` | `f32x8(0.5, …)` (04 L650) ; `f32x8::splat` (04 L276, L651) | 1 et 4 | **Deux formes** |

**Forme canonique.** R2 tel quel : `as` pour élargir, y compris entier vers flottant ; `exact` pour réduire en exigeant le succès ; `clamp` pour plafonner ; `from` en nullable ; `parse` pour le texte. **Réécrire** 04 L333, L374, L570 (`n as f32`), 09 L636 et 10 L338 (`n as f64`), 09 L333 et L341 (`as f64`). Ajouter une ligne R2 pour l'énumération (`as`).

---

## 10. Thème 9 : modules et visibilité

| Point | Occurrences | Lieux | Verdict |
|---|---|---|---|
| `use std::…` seul (01-06, 09, 10) | ≈ 70 | 01 L7-13 ; 02 L7-18 ; 03 L7-11 | Cohérent |
| `use crate::…` | 30 (08) + 3 (07) | 08 `main.axle` L14-27 ; `add.axle` L5-7 ; 07 L119, L120, L280 | **Deux styles** (01-06 n'ont pas de module) |
| Re-export | `pub use format::Format;` (08 `lib.axle` L4), `pub(crate) use add::AddCommand;` (`commands/mod.axle` L4-9), `pub(crate) use json::renderJson;` (`format/mod.axle` L7-8), `pub use file_store::FileStore;` (`store/mod.axle` L8-9) | 7 `pub use`, 8 `pub(crate) use` | **Sans `crate::`** en façade, alors que `format/mod.axle` L5 écrit `use crate::model::Task;` |
| Visibilité | `pub(crate)` : 8 use, 18 fn, 12 class (08) ; `pub class` : 31 (07) | — | **07 écrit `pub`** là où 08 écrit `pub(crate)` |
| `pub fn` dans un programme mono-fichier | 02 L234, L416 ; 04 L463 | — | Sous R11 (privé au fichier), ambigu |
| `__` (préfixe) | 0 dans les programmes ; stdlib : `time/datetime.axle` L369-435 | — | R11 : disparaît |
| `process` module ou type | `use std::sys::process;` (08 `main.axle` L11) ; `use std::sys::Process;` (04 L11) | — | **Deux écritures** |
| Arguments de la ligne de commande | `std::sys::cli::arguments()` (02 L462) ; `Process::arguments()` (04 L542) ; `process::arguments()` (08 `main.axle` L119, L132) | 3 | **Trois chemins** ; stdlib : `argc`, `argAt` (`sys/process.axle` L80, L103), `argParseOption` (`sys/cli.axle` L93), pas `arguments` |

**Forme canonique.** Un style d'import : `use crate::…` pour le paquet, `use std::…` pour la stdlib, sans `super::` ni chemin nu en façade (R11 ; `CLAUDE.md` §6 interdit seulement `super::super::`). Visibilité par défaut privée au fichier : retirer `pub` sur 02 L234, L416 et 04 L463 ; `pub` en 07 remplacé par `pub(crate)` là où le ré-export ne sort pas du paquet.

---

## 11. Thème 10 : chaînes, `println`, `"""`, `Duration`

| Point | Occurrences | Lieux | Verdict |
|---|---|---|---|
| `"""` multi-ligne | 01 (3), 02 (3), 03 (5), 05 (3), 06 (2), 07 (6) ; 04, 08, 09, 10 : 0 | 01 L476 ; 02 L392 ; 03 L495 | Cohérent avec R10 |
| Interpolation `${…}` | 380 | partout | Cohérent |
| `println(…)` nu | ≈ 40 | 01 L556 ; 02 L477 ; 04 L552 | Cohérent avec R10 |
| `Console::…`, `print(…)` | 0 | — | Cohérent |
| `eprintln(…)` | 02 (6), 07 (4), 08 (2) | 02 L464 ; 08 `main.axle` L86, L121 | **Absent de R10** |
| Caractère `'x'` | 05 L427, L435 ; 06 L276-278, L320 | — | Absent de SYNTHESE |
| Durée : littéraux `250.ms`, `2.s`, `3.days` | 01 L24 (proposé) ; 02 L29-32 ; 03 L24-25 ; 04 L47 (**`5.s`, non marqué**) | — | Cohérent sur le suffixe |
| Durée : type `Duration` | 01 (1), 02 (7), 03 (3), 04 (1), 07 (22), 10 (9) | — | Cohérent |
| **Temps en entier nu** | 10 : `nowMillis : i64` (×6), `expiresAtMillis : i64` ; 03 : `now`, `at : i64`, `STALE_AFTER_SECONDS : i64` (L22) | voir incohérence 8 | **Contredit SYNTHESE §4** |
| Pause : `pause(d)` | 02 L367, L640 (proposé) | — | Écriture 1 |
| Pause : `Async::sleep(d)` | 03 L442 avec `d : Duration` | — | Écriture 2 ; **type faux** (`concurrent/concurrent.axle:41` prend `ms : i64`) |
| Pause : `delay(d)` | 07 L1162 (proposé) | — | Écriture 3 |
| Pause : `sleep` libre | prelude `sleep = "std/sys"` ; `sys/sys.axle:138` (`ms : i64`) | — | Écriture 4 |
| Durée construite | `Duration::ofMillis` (10 L812, proposé) ; `Duration::fromSeconds` (07 L308, **non marqué**) | — | Deux constructeurs |
| Horloge | `Instant::now()` (02 L272, L417 ; 07 L261 ; 08 `session.axle` L47) ; `Instant::now().millisSinceEpoch()` (10 L79) | — | API absente (annexe A) |

**Forme canonique.** `println` nu, `"""` pour le multi-ligne, `"…${}"`. Temps : un seul type `Duration` pour les durées ; un type `Instant` déclaré pour les instants (à créer : il n'existe pas) ; aucun `i64` de millisecondes en paramètre public ; une seule fonction de pause `sleep(d : Duration)`, `Async::sleep` corrigé.

---

## 12. Thème 11 : noms de stdlib inexistants non marqués

Détail complet : **annexe A** (26 entrées). Synthèse :
- **Types absents** : `Instant`, `Date`, `Duration`, `TempFile`, `Eq`, `Hashable` ; `TimeoutError` (le prelude a `TimeoutException`, `prelude.toml:91`) ; `Closeable` (déclaré seulement dans `crates/4-runtime/axle_runtime/axle/lang.axle:49`, importé de `std::io` en 01 L9 et de `std::lang` en 03 L10, 04 L10, 07 L521, 10 L12).
- **Méthodes et fonctions absentes** : `.toLower()` (la stdlib a `toLowerAscii` et `toLowerCase(c : char)`), `.padEnd()`, `.toArray()` (la stdlib a `toByteArray`), `.takeAt()`, `T::typeName()`, `T::fromF64()`, `.toEpochMillis()`, `Instant::now()`, `Instant::EPOCH`, `Instant::fromEpochMillis()`, `Duration::fromSeconds()`, `Date::today()`, `argOption()` (la stdlib a `argParseOption`), `millisSinceEpoch()`, `Mask<V>`.
- **Type de paramètre faux** : `Async::sleep(ms : i64)` appelé avec un `Duration` (03 L442).
- **Chemin faux** : `std::lang::Exception` (01 L11) : le prelude le place dans `runtime/lang` (`prelude.toml:73`) et il est déjà auto-importé.

---

## 13. Thème 12 : infractions à ce que SYNTHESE §3 refuse

| Refus (SYNTHESE §3, registre) | Occurrences | Verdict |
|---|---|---|
| `T?` | **0** | Respecté |
| `&T`, `ref T`, `borrow` | **0** | Respecté |
| `class … extends Exception` | 0 (`exception … extends Exception`, 01 L36 : forme légitime) | Respecté |
| `mut` sur le **receveur** à l'appel | 0 | Respecté |
| `mut` sur un **argument** à l'appel | **13** : 04 L171, L384, L628, L630, L678, L682 ; 05 L798, L925, L1077, L1078 ; 09 (2) | **Non tranché** (le registre refuse le receveur, pas l'argument) |
| `own x` au site d'appel | **51** | **Contradiction SYNTHESE §3 / registre** |
| Receveur implicite | 0 (`self` partout) | Respecté |
| `finally` | 0 | Respecté |
| `let mut` | 0 (`var` partout) | Respecté |
| `Console::println` | 0 | Respecté |
| `Thread::run/create`, `.join()` | 0 | Respecté |
| `Async::all` (R5 : disparaît) | 0 dans les programmes ; **documenté** dans `concurrent/concurrent.axle:31-32` | **Contradiction stdlib / R5** |
| `:` pour l'héritage (R7 : `:` = « a le type ») | 0 dans les programmes ; **3 dans la stdlib** : `class Pattern : Closeable` (`text/regex.axle:24`), `trait InputStream : Closeable` (`io/io.axle:104`), `trait Channel : Closeable` (`concurrent/concurrent.axle:151`) | **Contradiction stdlib / R7** |
| `throw new` | 51 | Non refusé, mais contraire à la forme majoritaire (§6.3) |

---

## 14. Passages de SYNTHESE à corriger

| Passage | Problème | Preuve |
|---|---|---|
| Q3 (L330) | Son exemple `await async f(x) within d …` contredit sa règle « `async` seulement pour les coroutines stockées » | 07 L554 |
| Q4 (L331) | « `async fn` ne parque pas », « `main` hérite » : contredits par 29 `async fn` et 3 `main` | 02 L336, L461 ; 03 L533 ; 04 L541 |
| Q5 (L332) | `Interrupted` n'existe pas (c'est `InterruptedException`) | 02 L15 ; 10 L12 |
| Q9 (L336) | Paramètre non-`pub` « n'est pas un champ » : contredit par ≥ 7 `self.x` | 03 L111 ; 04 L384 |
| Q22 (L349) | `as` après `is` : les programmes l'écrivent | 01 L363-367 |
| R2 (L62) | `as` pour entier vers flottant : contredit par `f32::exact` (04) et `f64::exact` (09, 10) | §9 |
| R2 (L60-68) | Pas de ligne pour l'énumération vers entier | 07 L45 |
| R3 (L74-94) | « `@nom(clé: valeur)` partout » contredit ses propres exemples | §8 |
| R5 (L124-145) | `detach h` dans R5 ; 02 L433 et 07 L683, L1022 prennent une expression | §3 |
| R5 (L137) | « Disparaissent `Async::all` » : documenté par la stdlib | §12 |
| §3 (L249) | « `own x` au site d'appel est gardé » contre le registre (« removed ») | §5 |
| §4 (L261-271) | « Duration typé retenu sans débat » : 10 et 03 gardent des entiers | §11 |
| R7 (L154-159) | « `:` ne garde que “a le type” » : la stdlib écrit `class Pattern : Closeable` | §13 |
| §7 bis (fin) | Liste « à vérifier » incomplète : `Instant`, `Date`, `Duration`, `TimeoutError`, `Closeable`, `TempFile`, `Eq`, `Hashable` absents | Annexe A |

---

## 15. Décisions à prendre avant de réécrire

1. **`own` au site d'appel** : garder (SYNTHESE) ou retirer (registre). 51 sites en dépendent.
2. **`await f(x)` pour les `async fn`** : recommandé ; confirmer, car c'est le cas le plus fréquent de 07.
3. **Paramètre non-`pub` = champ privé** : recommandé (7+ sites, lecture simple) ; Q9 à réécrire.
4. **`parks`** : déclaré seulement sur les synchrones bloquantes ; `main` et les privées inférés. Retire 29 `async fn` et 27 privées.
5. **Exceptions** : une forme (`extends Base(args) { message = … }`), construction sans `new`.
6. **`mut` sur argument à l'appel** (13 sites) : non tranché.
7. **Lambda** : une syntaxe, `(x : T) => e` ou `|x| e`.

---

## Annexe A. Noms de stdlib non marqués `(proposé)` et absents de `crates/5-stdlib/axle_stdlib/axle/`

Vérification : `grep -rw` puis `grep -rwE "(class|struct|trait|enum|exception|fn) +NOM"` dans `axle/` ; `prelude.toml` ; `crates/4-runtime/axle_runtime/axle/lang.axle`.

| # | Nom | Écriture non marquée (fichier:ligne) | Constat |
|---|---|---|---|
| 1 | `Instant` (type) | 08 `src/store/file_store.axle:8` ; 08 `src/commands/list.axle:3` ; 08 `src/store/memory_store.axle:4` ; 08 `tests/store_test.axle:7` | Absent (`time/time.axle` : commentaires L2, L13) |
| 2 | `Date` (type) | 08 `src/main.axle:12` ; 08 `src/commands/add.axle:3` ; 08 `src/format/mod.axle:3` ; 08 `src/format/table.axle:4` | Absent (`time/datetime.axle` : `LocalDateTime`) |
| 3 | `Duration` (type) | 03 L24-25 ; 04 L47 | Absent (marqué ailleurs : 01 L24, 02 L29, 07 L75, 10 L13) |
| 4 | `Instant::now()` | 02 L272, L417 ; 07 L261 ; 08 `src/commands/session.axle:47` ; 10 L79 | Absent |
| 5 | `Instant::EPOCH` | 07 L266 ; 08 `src/model/task.axle:121` ; 08 `tests/store_test.axle:69` | Absent |
| 6 | `Instant::fromEpochMillis` | 08 `src/store/file_store.axle:59`, L162 ; 08 `tests/store_test.axle:37` | Absent |
| 7 | `Date::today()` | 08 `src/main.axle:101` | Absent |
| 8 | `Duration::fromSeconds` | 07 L308 | Absent |
| 9 | `TimeoutError` (type) | 10 L12 ; 04 L541 ; 03 L453 ; 07 L555, L705, L1053 ; 02 L416, L470 | Absent ; prelude : `TimeoutException` (`prelude.toml:91`) |
| 10 | `TempFile`, `TempFile::empty()`, `TempFile::withContent()` | 08 `tests/store_test.axle:62`, L76, L89, L99 | Absent ; pas de module `std::fs` |
| 11 | `Eq`, `Hashable` (traits) | 10 L96 ; 10 L125 | Absent |
| 12 | `Closeable` (chemin) | 01 L9 (`std::io::Closeable`) ; 03 L10, 04 L10, 07 L521, 10 L12 (`std::lang::…`) | Déclaré dans `runtime/lang` (`lang.axle:49`) |
| 13 | `Exception` (chemin) | 01 L11 | Déclaré dans `runtime/lang` (`prelude.toml:73`) ; import inutile |
| 14 | `argOption` | 07 L1288, L1298 | Absent (`sys/cli.axle` : `argParseOption` L93, `argParseFlag` L73, `argHasOption` L120) |
| 15 | `process::arguments()` | 08 `src/main.axle:119`, L132 | Absent ; aucune `fn arguments` dans `sys/` |
| 16 | `.toLower()` (`string`) | 07 L159, L163 ; 08 `src/model/priority.axle:43` ; 08 `src/format/mod.axle:21` ; 08 `src/store/mod.axle:36` | Absent ; stdlib : `toLowerAscii`, `toLowerCase(c : char)` (`text/boxing.axle:689`) |
| 17 | `.padEnd()` | 08 `src/main.axle:80` ; 08 `src/format/table.axle:61` | Absent |
| 18 | `.toArray()` | 04 L248 ; 06 L634 ; 08 `src/store/file_store.axle:85` ; 08 `src/store/memory_store.axle:68` ; 08 `src/commands/invocation.axle:48` | Absent (stdlib : `toByteArray`) |
| 19 | `.takeAt()` | 06 L890 | Absent |
| 20 | `T::typeName()` | 05 L329 | Absent ; proposé en commentaire (L327), appel non marqué |
| 21 | `T::fromF64()` | 09 L415 | Absent |
| 22 | `.toEpochMillis()` | 08 `src/format/json.axle:34` ; 08 `src/store/file_store.axle:36` | Absent |
| 23 | `millisSinceEpoch()` | 10 L79 | Absent |
| 24 | `Mask<f32x8>` (type) | 04 L283, L284, L652 | Absent de `axle/` et des crates Rust |
| 25 | `Async::sleep` avec `Duration` | 03 L442 | Présent (`concurrent/concurrent.axle:41`) mais `ms : i64` |
| 26 | `Shared` (`use std::concurrent::Shared`) | 02 (import), 07 (import) | Pas de déclaration dans `axle/` : type natif, import inutile |

Total : **26 entrées** dont **20 noms absents** de la stdlib, 3 chemins faux (`Closeable`, `Exception`, `Shared`) et 1 type de paramètre incohérent.

---

## Annexe B. Limites

- 05, 06, 07, 09, 10 relus par déclarations et comptages, non ligne à ligne. La logique métier (aliasing, types) n'est pas auditée.
- Aucun programme compilé (syntaxe cible).
- `copy` 09 L260 et 06 L760 : contre D1-bis, il faudrait lire le corps pour savoir si la copie est modifiée.
- `format(` (03 L492-493) et `.append` (08 `main.axle` L80) : présents dans `axle/`, signature non vérifiée.
