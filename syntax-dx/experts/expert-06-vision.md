# Axle — vision de la syntaxe, lentille mémoire, ownership et valeurs

Expert 6 sur 10. Lentille : ce que la syntaxe rend visible (qui possède, qui
libère, qui copie, qui prête en écriture) et ce qu'elle laisse au compilateur.
Le programme de référence est `scratch.axle`, dans le même dossier.

Chaque exemple « après » utilise la syntaxe proposée ici. Les exemples
« avant » sont cités depuis le dépôt (chemins et lignes vérifiés à la lecture).

---

## Résumé en six lignes

1. La **nature** d'une valeur (plate, possédée, à identité, partagée) s'écrit **une fois**, sur sa déclaration.
2. Un **nom qui meurt** (transfert, `own`) s'écrit **à la ligne où il meurt**, partout : appel, champ, conteneur, `spawn`, capture, `let`. Seul le `return` reste implicite, parce que la fin de la fonction le dit déjà.
3. **Un verbe, une conséquence** sur le nom : `own` tue le nom, `mut` le prête en écriture, `copy` en fait une valeur neuve, `drop` libère maintenant, `share` le rend compté, `unshare` tente de le reprendre.
4. **`new` = un objet** (identité, destructeur possible, exception comprise). Les valeurs (`{}`, `E::V(...)`, `[...]`) ne s'écrivent pas avec `new`.
5. **Le compilateur prouve, l'auteur demande** : pas de mot-clé de tier dans la source ; une assertion `@local` qui échoue à la ligne qui la pose ; l'emplacement observé dans l'éditeur.
6. **Les erreurs nomment le verbe et la ligne** qui ont tué ou libéré la valeur, au lieu d'un code seul.

---

## (a) Audit de l'existant

### A1. Une même ligne, deux sens selon une déclaration lointaine

La doc affirme le contraire de ce que fait le compilateur :

> « A line therefore has one meaning you can read without opening the struct's
> declaration: it copies, or it tells you to choose. »
> — `docs/public/memory/structs-copy-and-own.md` L25-26

Or `let b = a;` compile ou échoue selon le **type des champs** de `a`
(`structs-copy-and-own.md` L20-23 : tableau, objet ou `Shared<T>` à n'importe
quelle profondeur ⇒ `E0794`). Ajouter un tableau à `struct Buf` casse chaque
`let b = a;` du programme, à des lignes qui n'ont pas changé. La règle est
bonne ; l'endroit où elle se voit est mauvais : elle surgit à l'usage, pas à la
déclaration.

Le même piège existe pour `let` : sur une classe, `b.x = 99` passe ; sur un
struct, `p.x = 5` échoue (`docs/public/language/tour.md` L332-347). Le
mot-clé est identique, la sémantique dépend du type. Et une copie ratée
produit une erreur de plus : `var it = items[0]; it.tag = 7;` est `E0799`
(tour L349-359), parce qu'une lecture d'élément est une copie.

Enfin `mut` sur un nombre est refusé (`E0797`, tour L1229-1231) : le
marqueur d'appel dépend donc du type de l'argument, comme `copy`.

### A2. Un même verbe, plusieurs sens

`share` vit en trois formes : préfixe sur une valeur (`share x`, shared.md
L147-173 pour `share new`), allocation (`share new T(...)`), et type
(`Shared<T>`). `unshare`, `downgrade` et `upgrade` ajoutent trois verbes
(`docs/public/memory/shared.md` L211, L467-474).

`drop` est à la fois une instruction (`drop x;`, memory.md L598-603) et le nom
d'une méthode destructeur (`drop() { println(...) }`, memory.md L295 ; et
`tests/samples/compile_pass/exceptions/ctor_raises_after_object_field.axle`
L16). Un lecteur voit `drop` sans savoir s'il appelle ou libère.

### A3. Libérer : quatre gestes, dont un vieux nom

- `drop x;` (memory.md L598-605) : refusé sur un `T | null`, refusé sur un nom
  libéré sur un seul chemin.
- `x = null;` libère l'ancienne valeur (memory.md L652-666). Une affectation
  qui libère : le verbe est caché dans une valeur.
- La fin de portée.
- `defer` (memory.md L671-703).

Le mot `free` reste dans la table des tiers (memory.md L117 « `free` /
destructor ») et dans deux commentaires de samples
(`tests/samples/compile_fail/memory/free_of_a_borrowed_parameter.axle` L3-10 :
« `free` » et un renvoi à `free_of_an_owned_parameter.axle`). Le lecteur doit
deviner que `free` n'existe plus.

### A4. Construire : cinq formes pour « créer »

| Forme | Exemple cité | Sens |
|---|---|---|
| `new C(...)` | `docs/public/memory/memory.md` L217 | objet de classe |
| `C { ... }` | `docs/public/language/tour.md` L893 | valeur de struct |
| `E::V(...)` | `tests/samples/compile_pass/enums/payload_construct_destructure.axle` L22 | variante, sans `new` |
| `throw NotFound(path)` | `tour.md` L1477 | exception, **sans** `new` ; `throw new X()` est refusé (`docs/public/errors/error-handling.md` L311, E0001) |
| `spawn f(x)` | `tour.md` L1587 | tâche, ni `new` ni parenthèses de construction |

Un exemple de la même famille : `new T[n]` (memory.md L531-535),
`new unzeroed T[n]` (memory.md L579-583, refusé hors `unsafe`, `E0787`),
`share new T(...)` (shared.md L147-153). La règle qu'un lecteur reconstruit
est « `new` = objet, sauf les exceptions », et l'exception est une exception
d'objet.

### A5. Les marqueurs d'appel sont bons, mais ils s'arrêtent trop tôt

Le mécanisme de `docs/public/memory/structs-copy-and-own.md` L166-170 est le
bon : la fonction déclare, l'appelant écrit `mut`, `own` ou `copy`
(`fill(mut a)`, `keep(own a)`, `keep(copy a)`). Mais il ne couvre pas :

- **`spawn`** : `return spawn work(data)` garde `data` vivant sans rien écrire
  à l'appel (`docs/public/concurrency/tasks-and-async.md` L169-177). La
  contrainte n'apparaît qu'en erreur `E0509` (L59).
- **les closures** : les captures sont implicites (`tour.md` L1357-1360),
  `E0731` refuse les valeurs qui possèdent, sans liste visible.
- **les conteneurs** : `ArrayList`, `HashMap`, `HashSet` refusent les structs
  qui portent un tableau (`structs-copy-and-own.md` L236-243, `E0604`), et la
  doc ferme la porte : « they cannot ask you to choose … for each element ».
  C'est exactement le problème que `own` au site d'appel résout déjà.

### A6. Un code d'erreur, plusieurs sujets ; des codes qui ne disent pas le verbe

`E0001` désigne au moins six sujets :

- handler de `catch` sans valeur (`docs/public/language/conventions.md` L232-236) ;
- type de backing d'enum non entier et discriminant répété (`docs/public/language/enums.md` L56-59) ;
- `null` affecté à un nom non nullable (`tests/samples/compile_fail/null_assigned_to_non_nullable.axle` L1) ;
- `throw new X()` (`error-handling.md` L311) ;
- classe qui étend `Exception` (`error-handling.md` L853) ;
- entrée de closure (`tasks-and-async.md` L334).

`docs/public/errors/errors.md` L91 range `E0001`–`E0021` comme une plage de
« typing, shape, naming, arity… », et L104 range `E0501`–`E0506` en une seule
famille (consommé puis lu, consommé deux fois, `for … of` modifié, `drop` puis
lecture, `drop` sur un seul chemin). Les codes cités dans `docs/public/` sont 188
distincts, et 199 dans `crates/`. Un code qui désigne un
sujet est bon ; un code qui désigne une famille oblige à lire le message, et
le message ne dit pas le verbe.

### A7. `.` et `::` pour les membres de type

`docs/public/language/tour.md` L728-733 : `::` est réservé aux membres
statiques, et `.` sur un statique est `E0027`. Pourtant le même chapitre écrit
`i8.from(200)`, `i8.clamp(200)`, `i32.MAX` (tour L764-782), et les samples SIMD
écrivent `f64x4.splat(2.0)` (`tests/samples/compile_pass/simd/autovec_axpy_vs_manual_simd_agree.axle`).
Le lecteur n'a pas de règle : les primitives empruntent `.`, les classes `::`.

### A8. Cinq usages pour `:` et quatre pour `=`

`:` sert à l'annotation (`let x : T`), à l'implémentation (`class C : Tr`),
au type de `catch e : T`, à l'étiquette d'argument (`Texture::checker(size: 128)`,
tour L1329) et à la valeur par défaut (`r : f64 = 0.5`, tour L997).

`=` sert à la liaison, à la valeur par défaut d'un champ, et aux arguments
d'annotation : `@link(symbol = "write")` (tour L1742), mais `@vectorize(width: 8)`
(`docs/public/vectorisation/annotations.md` L80) et `@target(os = linux)`
(samples `tests/samples/compile_pass/target_*`). Deux syntaxes pour une même
idée : « nommer un paramètre ».

### A9. Séparateurs et signes de déclaration

- Les champs de classe acceptent `;` **ou** `,` (tour L88-89), et l'exemple
  `Account` du même chapitre mélange les deux (tour L1149-1157). `conventions.md`
  écrit `name : string,` dans `class Config`.
- Le destructeur s'écrit `drop() {` sans `fn` (ctor_raises_after_object_field.axle L16),
  alors que les méthodes s'écrivent `pub fn` (tour L48) et le constructeur
  `constructor(...)`. Trois formes pour trois membres spéciaux, aucune règle.

### A10. Génériques répétés et `size()` / `.length`

`let xs : ArrayList<i32> = new ArrayList<i32>();` (tour L1440 ; conventions.md
L54) écrit deux fois le même type, alors que l'annotation suffit. La taille
s'écrit `xs.size()` (`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`
L72) et `s.length` (shared.md L228) : une méthode pour un conteneur, une
propriété pour un tableau et une chaîne.

### A11. Les tiers sont invisibles dans la source, et on ne peut pas les demander

Le tier se lit seulement dans la HIR (`--emit=hir`, memory.md L199-203). Le
conservatisme de l'analyse d'échappement (`escape-and-promotion.md` L55-59)
est décrit, mais l'auteur n'a aucun moyen de dire « ce tampon doit rester
local » : si l'analyse échoue, il ne le saura qu'à la mesure de performance.
Le seul choix explicite est `share new` (shared.md L147).

### A12. Des fichiers qui parlent une autre langue

- `tests/samples/pending_features/codegen_incomplete/nested_class.axle` :
  `struct Point { x: i32, y: i32, }` (virgules), `fn main() {` sans type de
  retour, `a + b;` sans `return` (L15). Le même répertoire de tests n'est pas
  la syntaxe documentée.
- `tests/samples/pending_features/local_imports/nested.axle` L2 : `use super::helpers`,
  alors que la doc n'accepte que `crate::` (tour L1729).
- `docs/public/getting-started/hello.md` L31-34 : `fn main() : i32` pour le
  code de sortie, `fn main() : void` pour le scaffold.
- `tests/samples/compile_pass/memory/arena_array_per_iteration_scratch.axle` L11
  importe `argc` explicitement, et `std/sys/process` dit que `argc` est
  « auto-imported via the prelude » (`crates/5-stdlib/axle_stdlib/axle/sys/process.axle` L23).

### A13. Le handler inline a trois formes

- `expr catch e { ...; }` avec un `;` final obligatoire (tour L1431-1434) ;
- `try { } catch e : T { }` (tour L1403-1408) ;
- `try (a : T = init) { }` (tour L1540).

Le `catch` inline et le `match` ont la même tâche (produire une valeur par
cas), mais l'un utilise `catch e { }` et l'autre `pattern => valeur`. Le
`??` est une troisième manière de « valeur de repli ».

### A14. Ce qui est bon et doit rester

- Le marqueur d'appel `mut` / `own` / `copy`, côté appelant (A5 le prolonge).
- `Shared<T>` comme type, et `share new` comme seul choix explicite de tier.
- `! E1, E2` dans la signature, et l'interdiction du silence (tour L1381-1392).
- `let` / `var` : le nom est fixe ou mutable, point.
- `defer` en LIFO, et son ordre relatif aux destructeurs (memory.md L705-726).
- `pub` à quatre échelons, et `readonly` (tour L1107-1197).
- `match` expression et exhaustif, `=>` seul, `match type` (tour L559-598).
- `T | null` avec `?.` et `??` (tour L430-492).
- `extends` pour la base, `:` pour les traits (tour L117-133).
- `new unzeroed` sous `unsafe` : la promesse est visible.
- `await` comme seul verbe de `Future<T>`, `.join()` pour `Thread` (E0719, tour L1656).

---

## (b) Principes directeurs (hiérarchisés)

**P1. La nature est sur le type, la conséquence est sur la ligne.**
La nature d'une valeur (plate, possédée, identité, partagée) est écrite une
fois, sur la déclaration. La ligne d'usage écrit seulement ce que l'appelant
cède ou prête, ou ce que la fonction réclame. Aucune ligne ne change de sens
parce qu'un champ lointain a changé de type.

**P2. Une erreur tombe là où elle est causée.**
Une faute de nature (un tableau dans un struct « plat ») se signale à la
déclaration, une seule fois, pas à chaque usage.

**P3. Un verbe, une conséquence sur le nom.**
`own` : le nom meurt ici. `mut` : il est prêté en écriture, il vit.
`copy` : une valeur neuve. `drop` : libération maintenant. `share own x` :
passe en compté. `unshare` : tente de reprendre la valeur (résultat nullable).
Un mot n'a pas deux effets.

**P4. `new` désigne un objet, rien d'autre.**
Un objet a une identité et peut avoir un destructeur. Une exception en est
un, donc `throw new NotFound(path)`. Une valeur (struct, variante, tuple,
tableau littéral) ne s'écrit pas avec `new`.

**P5. Le compilateur prouve ; l'auteur demande et observe.**
Aucun mot-clé de tier dans la source. L'auteur peut *demander* une
propriété (`@local`), refusée à la ligne qui la demande. Il *observe* le
placement dans l'éditeur (indices en ligne), pas dans le texte.

**P6. Une forme par idée.**
`::` pour tout membre de type (y compris `i32::MAX`). `=>` pour tout choix de
valeur (bras de `match`, bras de `catch`). `@nom(clé: valeur)` pour toute
annotation. `;` pour tout séparateur de champ. `:` pour le type, et l'étiquette
d'argument, et rien d'autre.

**P7. Le conteneur est une fonction.**
Un `ArrayList` qui reçoit `own item` au site d'appel n'a pas besoin de savoir
si `T` est plat : la décision reste à l'appelant, comme pour toute fonction.
Le refus `E0604` disparaît.

**P8. Les diagnostics nomment le verbe et la ligne.**
Le code reste un identifiant stable. Le titre dit ce qui s'est passé
(« déplacée par `own` ligne 26 »), et l'aide donne le geste qui règle le cas.

**P9. La frontière se lit sans ouvrir le corps.**
Une signature, une liste de capture et un `spawn` disent quels noms meurent,
quels noms sont prêtés, quelles valeurs sont copiées.

Ordre de conflit : P1 > P3 > P2 > P4 > P5 > P7 > P6 > P8 > P9.

---

## (c) La syntaxe proposée, construction par construction

### C1. La nature sur la déclaration : `struct`, `own struct`, `class`

Avant (`structs-copy-and-own.md` L28-43) :

```axle
struct Buf {
    pub data : i32[];
    pub len  : i32;
}

fn main() : i32 {
    let a = Buf { data: [1, 2, 3], len: 3 };
    var b = copy a;      // E0794 sur la ligne d'avant si on oublie copy
    let c = own a;
    return c.data[0] - 1;
}
```

Après :

```axle
own struct Buf {        // a un tableau : la déclaration le dit
    data : i32[];
    len  : i32;
}

fn main() : i32 {
    let a = Buf { data: [1, 2, 3], len: 3 };
    var b = copy a;     // une valeur neuve, écrite
    let c = own a;      // a meurt ici, écrit
    return c.data[0] - 1;
}
```

Et si l'auteur écrit `struct Buf { data : i32[]; }` sans `own` : l'erreur est
sur la déclaration, « `Buf` contient un tableau : déclarez `own struct Buf` »,
une seule fois.

Justification DX. Le lecteur sait en tête de fichier ce que chaque usage peut
faire. Ajouter un champ ne fait plus casser des lignes lointaines.
Ce que cela dit au compilateur : le sema pose la nature une fois sur le type
(un stamp de déclaration), et le contrôle d'usage lit ce stamp, il ne rescanne
pas les champs à chaque site. Coût : un changement cassant, traitable par une
passe de migration (`axle fmt --migrate` ajoute `own` sur les déclarations
signalées).

Un struct plat sans tableau reste `struct`, et `let b = a;` copie sans écrire
de mot (P1 : la nature est plate, la copie est libre).

### C2. Le nom qui meurt s'écrit `own`, partout

Avant (`docs/public/memory/structs-copy-and-own.md` L183-193, et
`tests/samples/compile_pass/ownership/call_site_grants_mirror_the_parameter.axle`) :

```axle
fn summarise(batch : Batch) : Partial {
    // ...
    return Partial { stats: stats, rows: rows };   // stats meurt : invisible
}
stats.put(name, fresh);                            // fresh meurt : invisible
spawn summarise(batch);                            // batch meurt : invisible
```

Après :

```axle
fn summarise(own batch : Batch) : Partial {
    // ...
    return Partial { stats: own stats, rows: rows };
}
stats.put(name, own fresh);
jobs[i] = spawn summarise(own batch);
let c = own a;
let t = Thread::create(writeReport, own report, path);
let f = [own buf] (i : i64) => buf[i];        // capture de transfert
```

Règle : tout nom qui meurt est écrit `own` (appel, champ de struct ou de
classe, élément de conteneur, `spawn`, `Thread::create`, capture, `let`). Le
seul endroit où `own` est omis est `return x`, parce que la fin de la fonction
tue déjà le nom. Les temporaires (`keep(new Cell(1))`) n'ont pas de marqueur,
comme aujourd'hui.

Justification DX. Le lecteur voit chaque transfert dans la ligne. Le flow
lattice (E0501 et voisins) a des points exacts à suivre, ce qui rend les
messages plus précis.
Ce que cela dit au compilateur : la sortie d'un nom est un fait écrit au
site ; un `own` absent devient une erreur « écrivez `own` ici » plutôt qu'un
déplacement silencieux. Coût : une erreur nouvelle sur les sites qui
transfèrent sans marque aujourd'hui (migration mécanique : la passe ajoute
`own` là où le flux de propriété l'indique déjà).

### C3. Les conteneurs reçoivent `own` comme une fonction

Avant (`structs-copy-and-own.md` L236-243) : `ArrayList<Batch>` refusé
(`E0604`), « use a plain array of the struct ».

Après :

```axle
own struct Batch { rows : Reading[]; filled : i64; source : string; }

var queue = new ArrayList<Batch>();
queue.add(own batch);                  // le marqueur choisit, comme pour une fonction
let first : Batch | null = queue.take(0);   // retire et rend la valeur possédée
let peek : Batch | null = queue.get(0);     // emprunt en lecture seule (nullable)
```

Justification DX. Plus de refus de la bibliothèque : le même contrat que
toute fonction. `get` prête, `take` cède, `add` prend `own`. Le lecteur
connaît la conséquence sans lire `ArrayList`.
Ce que cela dit au compilateur : `ArrayList<T>.add` est une fonction
monomorphisée dont le paramètre est `own item : T` ; le sema contrôle le
marqueur comme pour toute fonction. Coût : `T` générique et « own sur
scalaire » demandent une règle (voir (f), R3).

### C4. Partage : `share new`, `share own`, `unshare`, `downgrade`, `upgrade`

Avant (`docs/public/memory/shared.md` L147-173, L211, L467-474) :

```axle
let s = share new Cache();   // allocation comptée
let t = share owned;         // consomme owned, sans marqueur
let u = unshare s;           // T | null
let w = downgrade s;
let x = upgrade w;
```

Après :

```axle
let s = share new Cache();      // allocation comptée : le verbe est le sien
let t = share own owned;        // consomme `owned`, comme tout transfert
let u = unshare s;              // inchangé : résultat nullable
let w = downgrade s;            // inchangé
let x = upgrade w;              // inchangé
```

Justification DX. `share` change de nature sans changer de nom : c'est une
allocation (`share new`) ou un transfert (`share own`). Le `own` de
`share own x` est le même marqueur que partout : la valeur meurt. Les trois
autres verbes restent, parce que chacun a un résultat différent.
Ce que cela dit au compilateur : `share own x` est un transfert ; le sema lit
le marqueur comme le ferait un appel. Coût : faible, une règle de parseur.

Le passage d'un `Shared<T>` à une tâche ou à un appel reste sans marqueur :
le handle est partagé, la fonction prend sa propre référence (shared.md
L294-301). C'est la seule exception écrite, et elle se justifie par le type.

### C5. Libérer : `drop x;` est le seul geste, y compris sur un nullable

Avant : `drop x;` (refusé sur nullable, memory.md L666), `x = null;` (libère,
memory.md L652-666), fin de portée, et une méthode `drop()` sans `fn`.

Après :

```axle
var buf : i32[] | null = new i32[1024];
if (done) {
    drop buf;            // libère et vide ; sans effet si déjà vide
}                        // fin de portée : libère si rempli
```

`x = null;` devient une simple affectation sans effet de libération : le
nullable porte la nuance « peut être vide », `drop` porte le geste. Le
destructeur s'écrit comme une méthode :

```axle
class Aggregator {
    fn drop(self) {        // exécuté quand la valeur est libérée
        self.byName.clear();
    }
}
```

Justification DX. Un seul mot pour libérer, un seul sens : le lecteur qui
voit `drop` sait qu'un bloc peut tourner. La même écriture marche pour un
nullable et pour un nom simple, ce qui supprime la règle « `drop` refuse
le nullable, utilisez `= null` ». Le destructeur a la forme de toutes les
autres méthodes.
Ce que cela dit au compilateur : `drop x` est une instruction ; le flow
lattice la traite comme aujourd'hui ; le nullable n'impose plus de chemin
spécial. Coût : `x = null` cesse de libérer, ce qui casse du code existant
(migration : la passe transforme `x = null` en `drop x;` là où l'ancienne
affectation libérait).

### C6. Les tiers : pas de mot-clé, une assertion `@local`, un indice observé

Avant (memory.md L199-203) : aucun moyen d'écrire ; la HIR montre
`stack` / `new` / `shared`. Après :

```axle
fn hotSpan(readings : Reading[], n : i64) : f64 {
    @local let scratch = new Scratch(n);   // assertion : rien ne sort de la fonction
    // ...
}
```

Si l'analyse n'arrive pas à le prouver, l'erreur est sur la ligne du `@local` :

```
[code à attribuer] Tampon demandé local, mais `scratch` sort par `return` ligne 14
   aide : retirez `@local`, ou ne renvoyez pas `scratch` ; le compilateur
          placera alors le tampon en arène ou sur le tas
```

Dans l'éditeur, un indice en ligne : `let scratch = new Scratch(n)  «arena»`.
La commande `axle explain scratch` donne la raison.

Justification DX. L'auteur pose une question qu'il peut vérifier, et ne
reçoit pas un mot-clé qu'il doit deviner. Le lecteur futur voit l'assertion,
et la raison reste dans l'outil, pas dans le texte.
Ce que cela dit au compilateur : `@local` est une précondition que le sema
vérifie avec son analyse d'échappement ; le codegen ne voit aucune différence
de syntaxe. Coût : une analyse plus fine si l'on veut peu de faux refus ; un
indice d'éditeur qui lit les stamps du sema (déjà disponibles, voir
`docs/internal/sema/analyses/lowering-stamps.md`).

### C7. `new` pour tout objet ; inférence des génériques depuis l'annotation

Avant : `throw NotFound(path)` (tour L1477), `throw new X()` refusé
(error-handling.md L311), `let xs : ArrayList<i32> = new ArrayList<i32>();`
(tour L1440).

Après :

```axle
exception NotFound extends IOException {
    path : string;
    constructor(path : string) {
        super("not found: " + path);
        self.path = path;
    }
}

fn lookup(path : string) : i32 ! NotFound {
    if (path.length == 0) {
        throw new NotFound(path);      // une exception est un objet : new
    }
    return 0;
}

let xs : ArrayList<i32> = new ArrayList();   // les arguments de type viennent de l'annotation
let ys = new ArrayList<i32>();              // ou explicitement si rien ne les fixe
```

Justification DX. Une règle : `new` alloue un objet. Une exception en est un,
donc elle suit la règle. Le lecteur n'a plus à retenir l'exception à la
règle. Les arguments de type répétés disparaissent quand l'annotation suffit.
Ce que cela dit au compilateur : `new C(...)` a une seule forme ; l'inférence
des génériques lit le type attendu de la liaison (un passage de sema déjà
nécessaire pour `let x = new Box(1)`). Coût : le parseur ne traite plus
`throw` comme un cas à part ; l'ancienne forme est une erreur avec une aide.

### C8. `::` pour tout membre de type

Avant : `i8.from(200)`, `i8.clamp(200)`, `i32.MAX` (tour L764-782) ; `f64x4.splat(2.0)`
(samples SIMD) ; `Temp::boiling()` avec `::` et `.` refusé (E0027).

Après :

```axle
let a : i8 | null = i8::from(200);
let c : i8 = i8::clamp(200);
let m : i32 = i32::MAX;
let v : f64x4 = f64x4::splat(2.0);
let w : f64x4 = f64x4::load(samples, 0);
```

Justification DX. Une règle : un membre de type se lit avec `::`, qu'il
s'agisse d'une classe ou d'un type primitif. Le lecteur ne se demande plus si
`i8` est une valeur ou un type.
Ce que cela dit au compilateur : la résolution de `Type::member` est une seule
voie (le nom à gauche est un type, pas une valeur) ; `.` reste pour les
membres d'instance. Coût : faible, et les samples SIMD et numériques
changent d'une ligne par occurrence.

### C9. Les bras `=>` et les sorties `throw` / `return` / `continue` sont des expressions

Avant (tour L1431-1434, `conventions.md` L232-236) :

```axle
let first : i32 = xs.removeAt(0) catch e { return 1; };   // trailing ;
let r = xs.get(0) ?? -1;
```

Après :

```axle
let first : i32 = xs.removeAt(0) catch e => return 1;     // bras d'expression
let r : i32 = xs.get(0) ?? throw new IllegalStateException("empty");
let text : string = read(path) catch e => {                // bras-bloc : doit sortir
    metrics.failed.add(1);
    continue;
};
```

Justification DX. `=>` introduit toujours « voilà ce que vaut ce cas », que
le cas soit un bras de `match`, un bras de `catch`, ou un repli avec `??`.
Le `;` final disparaît. `return`, `throw`, `continue`, `break` sont de type
« jamais » ; ils se placent là où une valeur est attendue.
Ce que cela dit au compilateur : le parseur accepte les sorties comme
expressions de type `!` (jamais), et le sema vérifie qu'un bras-bloc sort.
Coût : une règle de type pour `!` dans l'expression ; l'ancienne forme
`catch e { ...; }` est acceptée une migration plus.

### C10. La capture se lit dans une liste

Avant (tour L1357-1376) : capture implicite, `E0731` sur une valeur possédée.

Après :

```axle
let metrics = share new Metrics();
let report = Report { title: "r", lines: own lines };
let rowsRead = [shared metrics] () => metrics.rows.get();          // handle partagé
let sink = [own report] (line : string) => { report.lines.add(line); };   // capture de transfert
let scale = 2.0;                                                     // scalaire : pas de liste
let double = (x : f64) => x * scale;                                 // capture par valeur implicite
```

Justification DX. La liste dit quels noms une closure emporte, et comment
(`shared`, `own`, `copy`). Les scalaires se capturent sans écrire, comme les
arguments scalaires ne portent pas de marqueur (C2).
Ce que cela dit au compilateur : chaque entrée de liste est un transfert ou
un partage, et le flow lattice la traite comme un appel. Coût : la liste est
une syntaxe nouvelle ; le sema garde l'analyse actuelle pour les captures
implicites des scalaires.

### C11. Annotations : `@nom` ou `@nom(clé: valeur)`

Avant : `@link(symbol = "write")` (tour L1742), `@vectorize(width: 8)`
(annotations.md L80), `@target(os = linux)`, `@float(fast)` (tour L755),
`@heat(cold)`, `@upsert("probe")`, `@inline(never)`.

Après :

```axle
@link(symbol: "write")
extern "C" fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

@target(os: linux)
@vectorize(width: 8)
for (i of 0..n) { out[i] = a[i] + b[i]; }

@float(fast)
@inline(never)
fn mix(state : i32, v : i32) : i32 { return state ^ v; }
```

Règle : `@nom` seul pour un drapeau, `@nom(valeur)` pour une valeur
positionnelle unique, `@nom(clé: valeur, ...)` pour plusieurs. Le `=` n'existe
plus dans une annotation.

Justification DX. Une seule idée (« nommer un paramètre ») s'écrit avec `:`,
comme un argument d'appel et une étiquette.
Ce que cela dit au compilateur : une seule grammaire d'annotation ; le sema
valide chaque clé contre la liste de l'annotation. Coût : une migration de
la grammaire et des samples, mécanique.

### C12. Un seul séparateur de champ, `;`

Le parseur accepte `,` (tour L88-89). Une seule forme : `;`. Le formateur
réécrit `,` en `;` dans les déclarations de champs. Les littéraux gardent
`,` entre les champs (`Reading { sensor, value, at }`) : c'est une
expression, pas une déclaration. Coût : nul pour le parseur, un formatage.

### C13. Le destructeur et le constructeur ont la forme d'une méthode

```axle
class Stats : Summarised {
    pub count : i64;

    constructor(count : i64) {    // mot-clé propre : pas de fn
        self.count = count;
    }

    pub fn record(mut self) : void { self.count = self.count + 1; }

    fn drop(self) { }             // méthode spéciale, mais avec fn
}
```

Justification : `fn` marque tout ce qui s'appelle ou se libère ; le
constructeur reste un mot à part, parce que `new` le désigne déjà.

### C14. Taille : `.length` partout

`s.length` pour les chaînes et les tableaux (shared.md L228), `xs.length`
pour les collections, à la place de `size()`. Une propriété pour une même
idée. Coût : renommage dans la bibliothèque standard (`ArrayList.size`,
`HashMap.size`, `HashSet.size`).

### C15. Ce qui ne bouge pas

- `let` / `var`, et la règle « `let` fige le nom ; un struct est ses octets,
  une classe est une référence » (tour L332-347). Le message d'erreur dit la
  raison : « `p` est un struct : ses octets sont figés par `let`, déclarez `var` ».
- `match` avec `=>`, `match type`, `match` sur `bool` (la préférence de la maison).
- `for (x of xs)` et `0..n`, `0..=n`.
- `defer`, `try (...)`, `async fn`, `spawn`, `await`, `Thread::run`.
- `! E` dans la signature, `try` / `catch e : T` / `finally`.
- `pub` à quatre échelons ; `readonly`.

---

## (d) Table de cohérence : une forme par idée

| Idée | Forme unique | Partout où elle apparaît |
|---|---|---|
| Un nom meurt | `own x` | appel, champ, élément de conteneur, `let`, `spawn`, `Thread::create`, `share own`, capture `[own x]` |
| Un nom est prêté en écriture | `mut x` | appel (`reset(mut p)`), `mut self`, `mut p : T` |
| Une valeur neuve | `copy x` | `let`, appel vers `own` de struct, champ |
| Lecture | rien | appel, `self`, paramètre par défaut |
| Un objet | `new C(...)` | classe, exception, `new T[n]`, `share new` |
| Une valeur | `C { ... }`, `E::V(...)`, `[...]`, `(a, b)` | struct, variante, tableau, tuple |
| Un membre de type | `Type::nom` | statique de classe, `i32::from`, `f64x4::splat`, `i32::MAX`, `Enum::Variante` |
| Partage compté | `share new` / `share own x` / `Shared<T>` | allocation, transfert, type |
| Reprise | `unshare s` → `T \| null` | objet compté |
| Libération | `drop x;` | nullable, nom, tableau, tampon |
| Choix de valeur | `=>` | bras de `match`, bras de `catch`, lambda |
| Sortie d'un bras | `return`, `throw`, `continue`, `break` (type jamais) | bras de `catch`, `??`, `match` |
| Repli | `??` | nullable |
| Annotation | `@nom(clé: valeur)` | `@link`, `@target`, `@vectorize`, `@float`, `@local` |
| Étiquette d'argument | `nom: valeur` | appel, `new`, annotation |
| Type | `nom : T` | déclaration, paramètre, champ, `let` |
| Implémentation | `: Trait` | classe, struct, enum, trait |
| Base | `extends Base` | classe, exception |
| Séparateur de champ | `;` | déclaration de struct, classe, exception |
| Capture | `[own x, shared y] (...) => ...` | lambda ; scalaires implicites |
| Itération | `for (x of xs)` | tableau, conteneur, plage |
| Erreur | `! E` / `throw new E(...)` / `catch e : E` | signature, levée, traitement |

---

## (e) Ce que je supprime, ce que j'ajoute

### Je supprime

1. `share` en préfixe seul (`share owned` sans `own`) : remplacé par `share own`.
2. `x = null;` comme libération : remplacé par `drop x;`, et `x = null;` devient une affectation.
3. `throw X(...)` sans `new` : une exception est un objet.
4. `catch e { ... };` avec `;` final : le bras `=>` suffit.
5. Le `,` comme séparateur de champ de déclaration.
6. `.` sur un membre de type (`i8.from`, `f64x4.splat`).
7. `=` dans les annotations (`symbol = "…"`, `os = linux`).
8. `use super::` (`pending_features/local_imports/nested.axle` L2) : seuls `std::` et `crate::`.
9. `fn main()` sans type de retour (pending nested_class.axle L22) : `: void` ou `: i32`.
10. `size()` : `.length`.
11. Les mots périmés dans les commentaires et la doc : `free`, `Nullable<Class>`, `E0280` dans les samples et la table de tiers.
12. L'argument `argc` double (prélude et `use`) : une seule voie.
13. La plage `E0001`–`E0021` dans `errors.md` : chaque code désigne un sujet.

### J'ajoute

1. `own struct` (C1), et l'erreur de déclaration pour un struct qui porte un tableau, un objet ou un `Shared<T>`.
2. `own` au site de chaque nom qui meurt (C2).
3. Les conteneurs qui prennent `own` et rendent `T | null` par `take` (C3).
4. `share own x` (C4).
5. `@local` comme assertion (C6), et l'indice de placement dans l'éditeur.
6. L'inférence des arguments de type depuis l'annotation (C7).
7. `::` pour tout membre de type (C8).
8. Les sorties `return` / `throw` / `continue` / `break` comme expressions de type jamais (C9).
9. La liste de capture `[own x, shared y]` (C10).
10. Le titre de diagnostic qui nomme le verbe et la ligne (f, top 10).
11. `fn drop(self)` pour le destructeur (C13).
12. `axle explain <nom>` : la raison du placement et de la nature, en ligne de commande.

---

## (f) Risques, objections, coût d'implémentation

### R1. Le changement est cassant, et il est large

Les déclarations `own struct`, le `own` aux transferts, `drop` sur nullable,
`x = null` non libérateur, `new` pour les exceptions, `::` pour les types
primitifs : tout bouge. Le coût ne vient pas du parseur (quelques règles) mais
des passes de migration et des samples (plus de 3 000 fichiers `.axle` sous
`tests/samples/`, plus `examples/` et la bibliothèque standard). Une passe
de migration mécanique réduit le travail à une revue des cas que le flux de
propriété ne tranche pas.

### R2. Verbosité du `own`

Objection la plus probable : « c'est du bruit ». Ma réponse : le `own` est
écrit seulement là où un nom meurt, et le `return` reste implicite. Dans le
programme de référence (`scratch.axle`), il y a une quinzaine de `own` pour
479 lignes ; chacun dit une chose qu'un lecteur ne peut pas voir autrement.
Une analyse qui devinerait ces points est l'option que le demandeur a refusée.

### R3. Génériques et « own sur un scalaire »

Pour `fn push<T>(own item : T)`, l'appelant écrit `own x` même quand `T` est
`i32`. Deux choix :

- (a) `own` est permis sur tout type ; sur un type plat le nom reste vivant
  (la valeur est copiée). Le marqueur n'a plus le même sens selon le type.
- (b) `own` sur un type plat est une erreur (`E0795`). L'appelant doit savoir
  si `T` est plat : une généricité qui dépend du site.

Je choisis (b) avec une précision : `T` porte une borne `T : Movable` ou
`T : Plain`, écrite dans la signature, et la vérification se fait au site.
C'est le point le plus contesté (voir (g)).

### R4. Les tiers ne se demandent pas toujours

`@local` peut refuser du code correct si l'analyse ne prouve pas. Le
fonctionnement tient si l'analyse est exacte sur les cas courants ; sinon,
l'auteur doit restructurer. Le message doit nommer la ligne qui fait sortir
la valeur : sans cela, l'assertion est une source de frustration.

### R5. `x = null` non libérateur

Du code existant (memory.md L652-666 cite cet idiome) cesse de libérer. La
passe de migration transforme les `x = null;` qui libéraient en `drop x;`.
Un `x = null;` écrit à la main après changement ne libère plus : c'est le
comportement voulu, mais il peut surprendre.

### R6. `throw` et `return` comme expressions

Le type `!` (jamais) doit être accepté partout où une expression l'est.
Coût : une règle de sema et un test de non-régression sur chaque bras.
Bénéfice : `catch`, `??`, `match` et `if` expression deviennent une seule
grammaire.

### R7. Inférence des génériques depuis l'annotation

`let xs : ArrayList<i32> = new ArrayList();` demande un passage de
propagation du type attendu. Coût modéré : déjà nécessaire pour
`let x = new Box(1)`. Risque : un cas ambigu (`let x = new ArrayList();` sans
annotation) doit refuser avec une aide.

### R8. Les diagnostics qui nomment le verbe

Coût : chaque erreur de flux doit connaître le site de transfert et le verbe
qui l'a causé. Le flow lattice (`E0501`–`E0506`) a déjà les sites ; il faut
les transmettre au message. C'est du travail de rendu, pas de sémantique.

### R9. Le partage implicite dans les tâches

`spawn summarise(own batch, metrics)` : le handle partagé n'a pas de marqueur
(C4), le lot en a un. Un lecteur pourrait demander pourquoi l'un et l'autre
diffèrent. Réponse : le type décide (un `Shared<T>` est déjà un partage ; un
lot est une valeur). C'est P1, mais c'est une exception à voir dans la doc.

### Ce qui coûte cher

- L'analyse de placement (`@local`) et son explication : travail sema.
- La migration des samples : mécanique mais large.
- La réécriture de la bibliothèque standard autour de `own` pour les
  conteneurs (`ArrayList.add`, `HashMap.put`, `Thread.create`).
- L'indice de placement dans le LSP : nouveau canal de données.

### Ce qui coûte peu

- `::` pour les types primitifs (une règle de nom).
- Annotations `clé: valeur` (une grammaire).
- `;` seul comme séparateur de champ (formatage).
- `fn drop(self)` (forme).

---

## (g) Top 10 des changements, par ordre d'impact

1. **La nature sur la déclaration** (`own struct`), avec l'erreur à la déclaration. Supprime la cascade `E0794` à l'usage et rend chaque ligne lisible sans ouvrir le type.
2. **`own` au site de chaque nom qui meurt** : appel, champ, conteneur, `spawn`, capture, `let`. Le flux de propriété devient visible sans être deviné.
3. **Les conteneurs prennent `own`** (`add(own x)`, `take`, `get`). Supprime le refus `E0604` / `E0761` et la règle « utilisez un tableau ».
4. **`@local` et l'indice de placement** dans l'éditeur. L'auteur demande et observe le tier sans mot-clé dans la source.
5. **Un seul geste de libération** (`drop x;`, nullable compris). `x = null` n'est plus libérateur.
6. **Les diagnostics nomment le verbe et la ligne** qui ont tué ou libéré la valeur (`E0501`, `E0506`, `E0502`). Chaque code désigne un sujet.
7. **`new` = objet**, exception comprise ; inférence des arguments de type depuis l'annotation.
8. **`::` pour tout membre de type**, y compris `i32::from`, `i32::MAX`, `f64x4::splat`.
9. **`=>` pour tout choix de valeur**, et `return` / `throw` / `continue` comme expressions de type jamais (`catch`, `??`, `match`).
10. **La liste de capture** `[own x, shared y] (...) => ...`, scalaires implicites.

Petits, mais utiles : annotation `@nom(clé: valeur)` ; `;` seul pour les champs ;
`fn drop(self)` ; `.length` partout ; retrait des mots périmés dans la doc.

---

## Les trois points où les autres experts se tromperont

1. **Le « own partout » est du bruit, donc il faut de l'inférence.** Les
   experts en inférence (style Rust sans annotations, ou un système de
   durées implicites) proposeront de deviner qui meurt. Or le demandeur veut
   que la mort d'un nom soit visible ; deviner, c'est précisément ce qu'il
   refuse. L'écriture coûte une dizaine de mots par programme ; la lecture
   gagne la certitude. Je garde `own` et je le justifie.

2. **Les génériques se règlent par des bornes de trait.** Les experts en
   traits proposeront `T : Copy` / `T : Clone` partout pour décider des
   marqueurs. Or la nature doit se lire sur le type concret dans la signature
   et au site d'appel, pas dans une hiérarchie de traits que le lecteur doit
   remonter. Je propose une borne **explicite** (`T : Movable` / `T : Plain`)
   seulement quand le corps dépend de la nature, et je garde la nature sur la
   déclaration du type concret. C'est le point le plus discutable de ma
   proposition (R3).

3. **Les tiers doivent se voir dans la source.** Les experts qui veulent
   `stack` / `arena` / `heap` / `shared` comme mots-clés diront que l'auteur
   doit *écrire* le placement pour le garder honnête. Je dis non : un mot de
   tier est une promesse que l'analyse peut démentir, et le compilateur doit
   pouvoir refuser la promesse à la ligne qui la fait (`@local`) sans figer
   une décision de placement dans le texte. L'observation passe par l'outil,
   pas par la syntaxe. Le désaccord porte sur la confiance qu'on met dans
   l'analyse, et je la tiens pour bonne.

---

## Annexe : fichiers de référence

- Programme de référence : `/tmp/claude-1000/s/765837966066/scratchpad/haiku-06/scratch.axle` (479 lignes). Il exerce : `own struct`, `struct` plat, `class` avec `clone`, `drop`, `share new`, `share own`, `unshare`, `Shared` dans les paramètres, `own` au site d'appel et dans les champs, `spawn` avec `own`, `await all`, `async fn` avec `await`, `Thread::create` et `run`/`join`, `try (…)` ressource, `catch e => …` et `catch e => { …; continue; }`, `??` avec `throw`, `match` avec garde et bras-bloc, `match` sur un nullable, `match type`-free génériques bornés (`T : Measured`), type de fonction `(T) => bool`, liste de capture `[shared …]`, `@local`, `@vectorize`, `@unroll`, bornes d'entier `i64<0..8>`, `exception` avec champ et `super`, `enum` à charge, `impl Trait for Type`, trait avec méthode par défaut.
- Samples lus : `tests/samples/compile_pass/ownership/call_site_grants_mirror_the_parameter.axle`, `compile_pass/concurrency/async_four_worlds.axle`, `compile_pass/exceptions/ctor_raises_after_object_field.axle`, `compile_pass/structs/copy_of_a_struct_holding_an_object_clones_it.axle`, `compile_pass/enums/payload_construct_destructure.axle`, `compile_pass/unsafe/unzeroed_array_written_before_read.axle`, `compile_pass/memory/arena_array_per_iteration_scratch.axle`, `compile_pass/generics/match_type_tag.axle`, `compile_pass/simd/autovec_axpy_vs_manual_simd_agree.axle`, `compile_fail/ownership/double_consume_linear.axle`, `compile_fail/memory/free_of_a_borrowed_parameter.axle`, `compile_fail/concurrency/async_await_in_loop.axle`, `compile_fail/use_after_free.axle`, `compile_fail/null_assigned_to_non_nullable.axle`, `pending_features/codegen_incomplete/{nested_class,type_operations,match_nullable_enum_with_null,inherited_generic_method,try_catch_ctor_throw}.axle`, `pending_features/local_imports/nested.axle`, `examples/snake/src/model/snake.axle`, `examples/mario/src/main.axle`, `crates/5-stdlib/axle_stdlib/axle/{collections/arraylist,collections/hashmap,concurrent/concurrent,lang/lang,io/io,text/json,sys/process,net/http}.axle`.
- Couverture honnête : 13 pages de `docs/public/` sur 54 ont été lues, dont plusieurs en partie ; 16 samples de `compile_pass/` ont été lus (pas 25) ; 9 de `compile_fail/` et `pending_features/` ; 6 fichiers `examples/` et stdlib ont été lus en partie. Les conclusions sont tirées de ces lectures et des `git grep` ciblés, pas d'une lecture exhaustive.
- Docs lues : `docs/public/language/{tour,conventions,generics-and-traits,enums,pattern-matching}.md`, `docs/public/memory/{memory,shared,structs-copy-and-own,escape-and-promotion,refcount-and-transitions}.md`, `docs/public/concurrency/tasks-and-async.md`, `docs/public/errors/errors.md` (tête), `docs/public/errors/error-handling.md` (passages cités), `docs/public/getting-started/hello.md`, `docs/public/vectorisation/annotations.md` (passages cités), `docs/internal/language.md`, `docs/internal/frontend/README.md`, `docs/internal/memory/README.md`, `docs/internal/errors/README.md`.
- Non lu en entier, par économie : `docs/public/language/pattern-matching.md` au-delà de L150, `docs/public/concurrency/{async,async-io,concurrency-primitives}.md`, `docs/public/interop/*.md`, `docs/public/recipes/*.md`, `docs/public/toolchain/manifest.md`, `docs/internal/overview/north-star.md` (chemin absent du dépôt à cette adresse : `docs/internal/language.md` le renvoie en `docs/internal/north-star.md`, non tenté). Les conclusions ci-dessus ne reposent pas sur ces pages.
