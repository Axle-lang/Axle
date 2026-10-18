# 03 — Ce qui manque, par coût quotidien

Dix-neuf manques, classés du plus coûteux au moins coûteux **dans la vie d'un
développeur qui écrit du Axle**, pas par difficulté d'implémentation. (Le n°19 a
été ajouté après coup et numéroté à part pour ne pas remuer les autres — il se
lit avec le n°1, pas après le n°18.) Chacun porte :

- **aujourd'hui** — ce qu'on écrit réellement (souvent relevé dans smalt) ;
- **attendu** — ce qu'un développeur TS/Kotlin/Rust écrit sans y penser ;
- **bloqueur** — le mécanisme précis qui empêche, quand il est connu (le ledger
  interne nomme la plupart d'entre eux, ex. `[§116]`) ;
- **verdict** — manque réel / arbitrage assumé / à revisiter.

Une ligne en fin d'entrée dit ce qui **n'est pas** un manque, quand la tentation
existe.

*Les items retirés depuis la rédaction (correctifs livrés) : le `?` postfixe de
propagation, élargi puis supprimé, et la surcharge de constructeur, livrée.*

---

## 1. Itération générique — il n'y a pas d'itérateur

**Aujourd'hui** (smalt, des dizaines de boucles indexées + une douzaine de
boucles manuelles) :

```axle
for (i of 0..xs.size()) {
    let v : i32 = xs.get(i) ?? 0;      // le `?? 0` est là pour satisfaire le compilateur
    …
}

// sur une file d'événements, il faut écrire le protocole à la main :
while (events.hasNext()) { let e = events.next(); … }
```

**Attendu :**

```axle
for (v of xs) { … }
for (e of events) { … }
for (c of s) { … }                     // une string
```

**Bloqueur** : `[§116]` — `HirTypeDef::Trait` ne porte **ni paramètre de type ni
argument de type** (là où `Class` porte les deux). Donc `class C : Iterator<i32>`
**perd le `i32`** : `resolve_ctx.rs` jette les `generic_args` d'un type nommé
non-builtin, `supertypes.rs` ne garde que l'id du trait, et au retour des
métadonnées stdlib `next` revient en `TypeParam(0)` non lié — un implémenteur
réel est **rejeté** (E0029) au lieu d'être accepté. Conséquence visible :
`Iterator`, `Collection`, `List`, `Map`, `Set` sont déclarés dans
`collections.axle` et **n'ont aucun implémenteur dans tout le stdlib**.

**Verdict : le manque n°1 du langage.** Le type le plus utilisé (`ArrayList`)
n'est pas itérable, et le désucrage de `for` en dépend directement (le ledger le
dit : la forme correcte est `while (it.hasNext()) { let x = it.next(); … }`, et
il faut le `T` du binding manquant pour typer `x`).

Ce qui **n'est pas** le problème : `p[i]` sur un `ptr<T>` marche (lecture et
écriture), et `for (x of ch)` sur un canal a son échappatoire (`while` explicite
sur `recv()`).

---

## 2. Les blocs ne portent pas de valeur

**Aujourd'hui :**

```axle
let label : string;
if (ok) { label = "yes"; } else { label = "no"; }

let h : i64;
unsafe { h = openNative(); }           // `unsafe { … }` n'est pas une expression
```

**Attendu :**

```axle
let label = if (ok) { "yes" } else { "no" };
let h = unsafe { openNative() };
```

**Bloqueur** : `[§71]` — la grammaire n'a **aucun bloc porteur de valeur**.
`Token::Unsafe` n'est traité que dans `parse_statement`, donc `let h = unsafe {
… };` est *unexpected 'unsafe' in expression position*. Il n'y a pas non plus
d'`unsafe fn`. Et le bloqueur n'est pas le parser : un *tail-store* transfère la
propriété, et `drop_insertion` n'a pas la forme pour ça.

**Verdict : manque réel, et le plus surprenant pour un venu de TS/Kotlin/Rust.**
Le ternaire `?:` couvre le scalaire et rien d'autre — pas de bloc, pas de
plusieurs instructions, pas de `match`-libre. Le ledger note honnêtement que le
périmètre se décide avec : `unsafe` seul laisse une asymétrie de grammaire à
expliquer pour toujours, `if`/`match`/`unsafe` ensemble est cohérent et touche
l'insertion de destructeurs.

---

## 3. Les captures de closure sont minuscules

**Aujourd'hui :**

```axle
let add = (x : i32, y : i32) => x + y;        // OK — ne capture rien
fn make_adder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;                // OK — capture un scalaire par valeur
}
```

**Refusé** (chacun avec son code) :

| Forme | Code |
|---|---|
| capturer une valeur possédante / non scalaire | E0731 |
| écrire dans une capture | E0733 |
| une closure capturante qui entre dans `spawn`, ou vit à travers un `await` | E0734 |
| `async (params) => body` | E0700 |
| une closure qui référence `self` | E0700 |
| une closure capturante imbriquée | E0700 |

**Attendu :** capturer un objet, et le muter.

**Bloqueur** : la capture est **par valeur**, dans un environnement
`{ code, env }` dont la durée de vie est celle de la frame créatrice. Une
capture par référence exigerait une analyse de fuite sur l'environnement ;
une capture par move exigerait la propriété de l'objet capturé.

**Verdict : manque réel, et le plus grand écart avec TypeScript** après
l'itération. La conséquence en cascade est lourde : **`spawn` prend un *appel de
fonction*, jamais un bloc, et refuse toute closure capturante** — donc le
parallélisme réel se fait avec des fonctions libres + un argument `Shared<T>`.
smalt le documente comme un *choix* (avec un joli argument sur la lisibilité de
l'ordre stop/join/close), mais le motif `Thread::run(f, args…)` qui n'accepte
qu'un **nom de fonction** est une contrainte, pas une préférence.

À noter : une lambda **non capturante** s'hisse en fonction de premier niveau
(donc `cmp` peut se dégrader en pointeur C fin), et une capture de `Shared<T>`
est co-propriété avec refcount équilibré. Ce qui marche marche bien.

---

## 4. Pas de surcharge d'opérateurs

**Aujourd'hui** (smalt `math/`) :

```axle
let v = a.plus(b).scaled(2.0);
let d = v.dot(w);
let n = e.cross(f).normalized();
```

**Attendu :** `let v = (a + b) * 2.0;`

**Bloqueur** : `[§77]` (🔴) — aucun mot-clé `operator`, et surtout **bloqué par
`[§5.12]` : la résolution de surcharge ne détecte aucune ambiguïté**. Livrer la
surcharge au-dessus rendrait des appels silencieusement mal résolus, ce qui est
strictement pire que l'absence. Le ledger nomme aussi les deux formes
candidates : par trait (cohérent avec la conformance structurelle existante) ou
membre `operator +` réservé aux `struct` valeur (périmètre minimal, opt-in).

**Verdict : manque réel, et le seul de cette liste qui soit *bloqué par un autre
chantier*.** C'est aussi celui qui rapprocherait le plus le langage de sa
promesse de confort, parce qu'il touche la ligne la plus fréquente d'un jeu ou
d'un renderer.

**Conséquence indirecte non documentée** : smalt a **deux représentations de
`Color`** — un `struct` et un jeu de statiques entiers empaquetés — « plutôt
qu'un seul type qu'on pourrait utiliser arithmétiquement dans les deux cas ».
L'absence de surcharge se paie donc en duplication de type.

---

## 5. Pas de label de boucle

**Aujourd'hui :** sortir d'une double boucle exige un booléen sentinelle :

```axle
let found : bool = false;
for (i of 0..rows) {
    if (found) { break; }
    for (j of 0..cols) {
        if (grid[i][j] == target) { found = true; break; }
    }
}
```

**Attendu :** `outer: for (…) { for (…) { break outer; } }`

**Bloqueur** : vérifié, `StatementKind::Break` **ne porte pas de label**
(`crates/0-base/axle_ast/src/statement.rs`). La doc le dit sans le déplorer
(« nested loops are swallowed by the inner-most »).

**Verdict : manque réel, et le correctif le moins cher de toute la revue.** Un
champ dans l'AST, un dans le HIR, un label LLVM par boucle étiquetée.

---

## 6. Un trait générique ne lie pas ses arguments

Voir manque n°1 — c'est le **même bloqueur**, vu depuis l'autre bout. Ici
l'entrée existe pour dire que le problème n'est pas seulement l'itération :
**aucun** trait générique n'est implémentable aujourd'hui (`[§116]`), donc
`Collection<T>`, `List<T>`, `Map<K,V>`, `Set<T>` sont des décorations.

**Verdict : manque réel, chantier generics/traits identifié.**

---

## 7. Pas de motif de tuple, pas de motif de flottant

**Aujourd'hui :**

```axle
let (w, h) = clientSize();
match w { … }                     // il faut déstructurer avant de matcher
```

**Attendu :** `match clientSize() { (0, _) => …, (w, h) => … }`

**Bloqueur** : `[§112]` — `axle_ast::pattern::Pattern` porte sept formes et ni un
produit à N champs ni un flottant n'en fait partie ; les deux tombent en
`HirPattern::Unsupported`. Le bloqueur du **flottant** est honnête et sérieux
(`-0.0 == 0.0` est vrai, `NaN == NaN` est faux, et le stdlib tranche de deux
façons incompatibles). Celui du **tuple** est l'exhaustivité d'un produit à
labels, qui n'est pas local (il n'existe pas de pendant « produit » à
`missing_enum_variants`).

**Verdict : le tuple est un manque réel ; le flottant est un arbitrage à
trancher, et le message d'erreur actuel nomme la mauvaise cause**
(`NON_LITERAL_EXPR`).

---

## 8. Pas de `match` total sur une hiérarchie de classes

**Bloqueur** : `[§5.6]` — il n'y a pas de `sealed`, et `match_expr` décline
l'exhaustivité sur une classe. Il faudrait RTTI + une analyse de fermeture de
l'ensemble scellé.

**Verdict : manque réel, mais atténué** : le langage pousse vers l'`enum`
(unions inline, exhaustivité vérifiée), donc l'usage normal ne bute pas. Le cas
douloureux est celui de smalt : `EventKind` est un `enum` et `Event` est un
**struct plat** avec un champ `kind`, précisément parce que chaque producteur
construit « un événement par message OS avec un préfixe partagé ». Le motif est
justifié dans le code (une table de décodage se lit mieux qu'un constructeur par
variante), mais on perd l'exhaustivité : **rien ne vérifie que la table de
décodage couvre tous les `EventKind`**.

---

## 9. `ptr<T>` n'est pas de première classe

**Aujourd'hui** (smalt `kernel/raw`) :

```axle
unsafe { return (*(p as ptr<Msg>)).message; }    // pas de `p.message`
```

**Bloqueur** : `[§70]` — `HirType::peel_class_id` s'arrête à `HirType::Ptr`,
donc `p.champ` est **E0016** et `(*p).champ` est obligatoire ; et
`hir_builder/expr/binary/arith.rs` n'a aucun bras `HirType::Ptr`, donc **`p + n`
est E0001** (alors que `p[i]` marche, lecture **et** écriture).

**Verdict : manque réel, mais avec un vrai garde-fou à préserver** : le ledger
note que retirer `p.champ` en sucre retirerait la propriété « tout
déréférencement est visible ». Il propose `p.offset(n)` / `p.byteOffset(n)` — le
nom porte l'unité — ce qui est la bonne réponse.

---

## 10. Pas d'unions — un `enum` à payload ne peut pas en porter un autre

**Bloqueur** : `[§78]` (🔴) — l'union étiquetée est **inline**, dimensionnée à la
plus grande variante, donc un payload récursif n'a pas de taille. Trois issues
nommées : indirection pour le cas imbriqué (un `malloc` là où le modèle promet
l'inline), rester refusé mais mieux le dire (un code dédié qui nomme le
contournement `Shared<Inner>`, déjà admis), ou union inline récursive avec
plafond de profondeur.

**Verdict : manque réel mais rarement touché.** Le payload accepte déjà un
scalaire, un `enum` **sans payload**, `string`, un objet possédant,
`Shared`/`Weak`, un tableau dynamique. Donc `Event::KeyDown(Scancode, bool)`
serait **écrivable aujourd'hui** ; smalt a choisi le struct plat pour d'autres
raisons. À traiter en dernier, sauf que **l'absence d'un bon message coûte
déjà** : le code dit *« a tuple, vector, or payload-bearing `enum` is not »*
alors que la vraie limite est le **dimensionnement inline**.

---

## 11. Pas de surcharge de fonction

**Aujourd'hui :**

```axle
platform.open(WindowDesc { title: "game", w: 1280, h: 720, resizable: true })
```

**Attendu :** `platform.open("game", 1280, 720)` et une surcharge pour le reste.

**Bloqueur** : même racine que la surcharge d'opérateurs (`[§5.12]`, aucune
détection d'ambiguïté). Aucun `DefaultValue` n'existe sur `Parameter`.

**Verdict : arbitrage** — le motif *options record* est bon, se lit, et grandit
sans casser les appelants (défauts par champ + `..base`). Le coût est réel mais
borné. *(La surcharge de **constructeur**, elle, est livrée : plusieurs
`constructor`s par classe, choisis par arité puis par type ; le motif *options
record* n'est donc plus imposé à la construction.)*

---

## 12. Pas d'`assert`, et l'abandon dur passe par un module FFI

Voir [`02-nomenclature-et-chemins.md#les-chemins-à-raccourcir`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#les-chemins-à-raccourcir).
`[§73]` note par ailleurs qu'il n'existe **aucune** assertion à la compilation
(`static_assert`), alors que `sizeof`/`offsetof` sont déjà des nœuds AST et
qu'`int_eval` évalue déjà des entiers — le substrat est là.

**Verdict : manque réel, pas cher, et double** (runtime + compile-time).

---

## 13. Pas de globals mutables

**Bloqueur** : `[§38]` — un champ `static` est matérialisé au site d'usage,
donc c'est une **constante**, et `Class::MAX = 7` n'a pas de forme. Il n'y a non
plus aucun `HirLValue::Global` : l'AST **ne sait pas écrire** dans un global.

**Conséquence, et c'est le point intéressant :** cette absence n'est pas neutre,
elle **force le stdlib à rester natif**. `std::sys::getProperty` /
`setProperty` (la table de propriétés process-wide) est décrite dans la doc
comme *« the one member of this group that stays native : it is process-wide
mutable state, and Axle has no module-level `mut` »*. Idem pour toute table
cachée. Donc le manque de global mutable **bloque une partie de la migration
natif → Axle**.

**Verdict : arbitrage assumé, mais son coût est caché.** Le ledger mesure
pourtant le travail : `HirGlobal` gagne `mutable: bool`, `HirLValue` gagne
`Global(GlobalId)` (4 sites d'exhaustivité), codegen définit le global
adressable — **et deux pièges** identifiés : `licm::invariance` considère une
lecture de global comme invariante (donc un miscompile silencieux si on le rend
mutable), et `get_or_create_internal_global` rend un global **par module** (donc
deux unités de codegen liraient et écriraient deux mémoires, en IR valide).
C'est un chantier précisément borné.

---

## 14. `T | null` refusé sur un `struct` qui possède une ressource

**Bloqueur** : `[§21.8]` — la représentation taguée `{ present, value }` est
réservée aux types valeur **inertes** (`is_inert_value_type`). Un `struct` qui
porte une `string`, un objet, un `Shared`/`Weak` ou un tableau est refusé par
`hir_checks::nullable_repr`, avec un message qui **nomme la raison** — et c'est
ce qui rend le refus acceptable. Le bloqueur est le teardown conditionnel :
`drop_insertion` n'émet pas « libère si le flag est vrai ».

**Verdict : manque réel, mais le diagnostic est bon.** La correction tient en une
fonction le jour où le teardown conditionnel existe.

---

## 15. `dyn Trait` ne livre pas la distinction qu'il annonce

`dyn Trait` résout vers le **même type trait** et le même dispatch RTTI que
`Trait` : c'est un **marqueur de clarté**, pas un objet-trait distinct (la page
`traits-and-generics.md` le dit : « the real fat-pointer representation is a
later phase »).

**À ne pas confondre avec l'hétérogénéité, qui marche** : `dyn Mob[]` avec des
types concrets différents **compile** — le dispatch passe par l'en-tête RTTI de
chaque objet, et l'`is` + `as` prouvé donne la vue concrète
(`if (m is Flies) { (m as Flies).flee(); }`). Ça ne demande aucun *fat pointer*.

**Verdict, réduit à ce qui reste vrai** : un mot qui laisse croire à une
distinction et n'en produit aucune coûte plus cher que son absence. À finir (le
fat pointer est un chantier identifié) ou à retirer du tour utilisateur.

---

## 16. Pas de `pub(dir)` / `pub(port)`

**Bloqueur** : `[§79]` — et le ledger note que ce n'est pas un ajout mais un
**revirement** : `overview/ports.md` place explicitement l'invariant
« aucun fichier portable ne nomme un port » côté bibliothèque, avec son
argument. La sortie intermédiaire proposée — un `axle ports --check` qui
vérifie la propriété sans nouvelle syntaxe — ne contredit rien et se livre seule.

**Verdict : manque mineur.** smalt tient cet invariant avec son propre
`tools/check_seam.sh` + `--selftest` (qui plante la violation et vérifie que le
check échoue). C'est exactement le genre de règle qu'un compilateur devrait tenir
lui-même, mais la bibliothèque s'en sort bien.

---

## 17. Concurrence et IO async : le trou est précis

Ce qui **marche** : `spawn` → `Future<T>` + `await`, `async fn` → `Future<T>` +
`await`, `Thread` + `.join()`, `Async::sleep`, `t.timeout(ms)`,
`Async::all(futures)`, les canaux/locks/atomics/latches de `std::concurrent`, et
les IO **réseau** asynchrones (`Socket.connectAsync/readAsync/writeAsync`,
`ServerSocket.acceptAsync`, `dnsResolveAsync`).

Ce qui **manque**, et c'est nommé :

- **Les fichiers n'ont aucune orthographe asynchrone** —
  `FileInputStream.readAsync` / `FileOutputStream.writeAsync` n'ont **jamais
  été écrits** (ni la méthode `.axle`, ni le shim). Un programme qui doit lire
  200 fichiers ne peut pas les chevaucher. C'est le manque le plus concret de
  cette entrée.
- **`HttpClient::getAsync` est écrit en Axle et fait un `spawn`** — donc ça
  marche, mais par composition, pas par un vrai chemin IO asynchrone.
- **`BufferedInputStream` / `BufferedOutputStream` polymorphiques** n'existent
  pas : bloqués sur le codegen des champs typés trait (`own` / `shared` parsent
  mais ne se baissent pas). Les wrappers texte actuels sont **file-only**, ce
  qui est une limite de conception visible dans l'API
  (`BufferedReader(input : FileInputStream)`).
- **`AtomicReference<T>`** manque (bloqué sur les génériques).
- **Un `Thread` non joint garde sa place de registre pour toujours** ([`§130`]).

**Verdict : manque réel mais bien borné.** Le modèle à deux backings est bon ;
c'est le catalogue d'opérations qui est incomplet, et le trou le plus visible est
le fichier.

---

## 18. Les non-signés ont une surface incomplète

Le *receiver gate* admet désormais les quatre largeurs non-signées (`min` /
`max` / `toHex` / `toBin` / `toString`), donc `u.abs()`-style et les conversions
de base par la valeur marchent. Ce qui manque encore ([`§20`]) :

- **`parseU32` / `parseU64` n'existent pas.**
- **Le formatage / parsing par base est signé seulement** dans
  `axle/text/boxing.axle` (aucune variante non signée exposée).
- **Aucune constante nommée** : le max d'un `u32` s'écrit `4294967295` ou
  `~(0 as u32)`.
- **`const SEED : u32 = 7;` au niveau fichier est refusé** (E0001, avec un
  message *faux* : « declared 'value' but its initializer is 'integer' »), alors
  que le **même `const` en local est accepté**. Cause : `eval_int_literal` n'a
  de bras que pour `I8`/`I16`/`I32`/`I64`.

**Verdict : manque réel, et le plus irritant des quatre points.** smalt a écrit
un md5 en Axle et a dû laisser sa graine xorshift en `const` **local** pour
cette raison exacte — c'est-à-dire que les non-signés, qui sont *le* type du
travail sur les bits, ont la surface la plus pauvre du langage.

---

## 19. Une collection ne peut pas posséder ses éléments — et c'est **haut** dans la liste

> Numéroté en dernier pour ne pas renuméroter les précédents ; **à traiter
> avec le n°1**, pas après le n°18. C'est un manque majeur, et je l'avais
> sous-traité.

**Aujourd'hui**, vérifié en lançant le compilateur :

```axle
class Job { n : i32; constructor(n : i32) { self.n = n; } drop() { } }
let jobs : ArrayList<Job> = new ArrayList<Job>();
```

```
[E0604] generic collection element `Job*` must be a value or primitive type
Help: storing owned/heap-class elements in a generic collection is not yet
      supported — use a value/primitive element type.
```

Il faut donc `ArrayList<Shared<Job>>` + `new shared Job(…)` : le partage par
compteur de références devient le **seul** moyen de mettre un objet dans une
collection, alors que c'est précisément ce que `Shared<T>` est censé ne pas être
(un choix explicite de partage, pas la condition d'entrée).

**Ce qui n'est PAS en cause**, et il faut le dire parce que la confusion circule :
**un `string[]` en retour de fonction compile** (`fn parts() : string[] { return
["a", "b"]; }` — vérifié). La raison pour laquelle `Pattern::split` rend une
`string` jointe par `\n` n'est donc pas une limite du langage sur les tableaux
d'éléments possédants : c'est une **liaison `extern "C"`** (`regex.axle`), et un
tableau de chaînes ne traverse pas l'ABI.

**Bloqueur** : la machinerie de *reclaim* par élément. Le ledger la suit déjà —
`§3.2` (ce qui bloque les collections pure-Axle), `§81` (les collections qui
possèdent un élément de classe « se ferment d'un bloc »), et
`.claude/audit/design/owned-collections.md`. Donc ce n'est pas un manque
inconnu, c'est un manque **sous-pondéré** : `Shared<T>` a été livré comme la
réponse, et la réponse est devenue la seule voie.

**Verdict : manque réel, et il touche la couche `enum`/collection** — donc le
cœur de « modéliser des données », là où le langage est le meilleur ailleurs.

---

## Ce qui n'est **pas** un manque (et qu'il ne faut pas « corriger »)

- **Pas de `null` implicite, pas de `Option<T>`** : `T | null` + `?.` + `??` +
  narrowing est plus léger, et les primitives sont non-nulles par défaut.
- **Pas d'héritage multiple de classes**, seulement de traits.
- **Pas de GC, pas de `free` manuel.**
- **Pas d'`interface`** (c'est `trait`), pas de `extends`/`implements`
  (c'est `:`), pas de `arrow function` (c'est `=>`), pas de `this` (c'est
  `self`). Les cinq décisions sont cohérentes et documentées dans
  `north-star.md` — le langage a **un** mot par concept là où TS en a trois.
- **Pas d'ASI** : le `;` est obligatoire. Cohérent, prévisible, et ça ne
  surprend personne venant de TS.
- **Pas de `switch`** : `match` fait les trois travails (branchement, test,
  déstructuration) et vérifie l'exhaustivité.
- **Le `shadowing`** est permis (`let x = 1; let x = "s";`), ce que Rust
  autorise et Java refuse. Rien à redire.
