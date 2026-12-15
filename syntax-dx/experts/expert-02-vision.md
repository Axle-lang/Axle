# Axle — vision DX de la syntaxe (lentille : écriture, lecture, courbe d'apprentissage)

Expert 2 sur 10 — rapport haiku-02. Périmètre : toute la syntaxe, du mot-clé à la
grammaire des annotations. Fichiers de référence de cette vision :
`scratch.axle` (même dossier, 547 lignes) écrit dans la syntaxe proposée.

Conventions de ce document : **Avant** = syntaxe actuelle, citée d'un fichier réel ;
**Après** = syntaxe proposée. Les chiffres marqués *mesuré* sont des comptages
`grep` sur `tests/samples/` ; les autres sont des lectures de pages et de fichiers.
Rien n'est inventé : quand une API stdlib n'existe pas dans le dépôt, le
programme d'exemple le dit dans son en-tête.

---

## Résumé en six lignes

1. Axle a déjà de bonnes idées à garder : le marqueur écrit au site d'appel
   (`reset(mut p)`, `keep(own b)`), `=>` comme seule flèche de match, les
   conversions qui disent leur intention (`T.from`, `T.clamp`, `T.exact`), le
   `!` des erreurs, `??`/`?.`, les arguments nommés.
2. Le plus gros coût d'apprentissage vient de **symboles à plusieurs sens**
   (`|`, `!`, `::`, `&`, `=>`) et de **formes doublées** (`share new` / `Shared<T>`,
   `await all` / `Async::all`, `T | null` / `?` absent, `if` / ternaire / `match`).
3. La plus grosse cérémonie est **le constructeur qui recopie ses paramètres**
   (1 338 `constructor(` dans `tests/samples/compile_pass`, dont au moins 155
   d'une seule ligne `self.x = x;`) et **l'exception qui forwarde son message**
   (41 `super(message)`).
4. Trois règles dépendent du contenu d'un type au lieu du geste écrit : la copie
   de struct (`let b = a;` copie ou refuse selon les champs), la portée de `let`
   (protège une struct, pas un objet), la largeur d'un littéral (`s + 100` avec
   `s : i8` est un `i32`, `u != 255` avec `u : u8` est un `u8`).
5. La proposition : un symbole = un sens ; une grammaire par sorte de chose ;
   `name: value` partout ; `new` pour toute instance ; constructeur primaire ;
   champs `let`/`var` comme les variables ; méthode sans `self` = statique ;
   copie explicite de struct ; un style d'import ; annotations `@nom(clé: valeur)`.

---

## (a) Audit de l'existant

### a.1 Symboles surchargés

Un lecteur qui rencontre un symbole doit deviner lequel de ses sens est
visé. Axle en a plusieurs, par symbole :

| Symbole | Sens rencontrés | Où |
|---|---|---|
| `\|` | OU bit à bit · motif « ou » · union nullable `T \| null` · union de `catch` | `docs/public/language/tour.md` l.656 (bit à bit), l.180-183 (motif « ou »), l.441 et `docs/internal/language.md` l.16 (`T \| null`), l.1498 (`catch e : IOException \| ParseException`) |
| `!` | erreurs `: i32 ! E` · négation `!x` · `!is` · `!=` | `tour.md` l.1395 ; `tests/samples/compile_pass/collections/arraylist_sort.axle` l.34 (`if (!sortedAscendingI64(l))`) ; `tour.md` l.678 (`!is`) |
| `?` | `?.` · `??` · ternaire `c ? a : b` | `tour.md` l.457, l.625, l.719 |
| `=>` | bras de `match` · lambda · type de fonction | `tour.md` l.564, l.1346, l.1363 ; `tests/samples/compile_pass/ffi/c_function_pointer_callback.axle` l.17 (`extern "C" (ptr, ptr) => i32`) |
| `&` | ET bit à bit · adresse dans un bloc `unsafe` | `tour.md` l.674 ; `c_function_pointer_callback.axle` l.32 (`(&xs[0]) as ptr`) |
| `::` | chemin de module · membre statique · variante d'enum · `Async::sleep` | `tour.md` l.728-733 ; `conventions.md` l.153-160 (la casse seule distingue) |
| `as` | cast · backing type d'enum · renommage d'import | `tour.md` l.206, l.156 (`enum Level as i8`), l.1733 (`use … as quit`) |
| `=` / `:` dans les annotations | `@link(symbol = "write")` et `@vectorize(width: 4)` | `tour.md` l.1742 et l.1784 ; *mesuré* : 45 annotations avec `=`, 3 avec `:` |

Le cas le plus coûteux est `|`. Il a quatre sens et l'union nullable est la
seule forme que les lecteurs TypeScript reconnaissent sans effort. Le cas le
plus discret est `!` : dans `if (!sortedAscendingI64(l))`, la même ligne porte
la négation et, plus haut dans le même fichier, l'erreur `: i64 ! IndexOutOfBoundsException`.

### a.2 Cérémonie et répétition

- **Arguments de type répétés.** `let intBox : Box<i32> = new Box<i32>(42);`
  (`docs/public/language/generics-and-traits.md` l.140). *Mesuré* : 282 déclarations
  de la forme `let x : G<…> = new G<…>(`, où le type est écrit deux fois.
  La même répétition est dans `tour.md` l.1440 : `let xs : ArrayList<i32> = new ArrayList<i32>();`.
- **Constructeurs qui recopient.** `tests/samples/compile_pass/` compte 1 338 lignes
  `constructor(`. Au moins 155 d'entre elles tiennent sur une ligne et ne font
  que `self.x = x;` (approximation par motif). La stdlib en compte 41
  (`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` l.61 pour l'un
  d'eux).
- **Exceptions qui forwardent leur message.** `tests/samples/compile_pass/errors/try_with_resources.axle`
  l.20-24 : `exception Boom { constructor(message : string) { super(message); } }`.
  Même motif dans `exceptions/error_set_bang.axle` l.8-12. *Mesuré* : 41 `super(message)`.
- **Un membre sans son mot.** `drop() { … }` (destructeur) est écrit sans `fn` dans
  `tests/samples/compile_pass/exceptions/ctor_raises_after_object_field.axle`
  l.16 et l.31, alors que chaque autre méthode a `fn`. *Mesuré* : 250 lignes
  commençant par `drop()` (déclarations et appels confondus).
- **Trois façons de nommer une constante de classe ou de fichier.** `const` au
  niveau fichier (`tour.md` l.362), `pub static X : T = v;` dans une classe
  (`tour.md` l.1151 ; *mesuré* 53 occurrences de `pub static`), `static fn`
  (*mesuré* 55), et `readonly` pour un champ écrit une fois (*mesuré* 5).
- **Deux façons de choisir une valeur.** Le ternaire `lum > 0.5 ? 7 : 3`
  (`tour.md` l.719, `creeper_shape_destructure_from_match.axle` l.48, *mesuré*
  39 fichiers) et `match` sur un booléen. La mémoire du projet indique que
  `match c { true => A, false => B }` est le style voulu ; le ternaire est donc
  une seconde voie qui ne sert à rien.
- **Deux mécanismes de fermeture de ressource.** `try (a : T = init) { … }`
  (`errors/try_with_resources.axle` l.76, *mesuré* 28 occurrences) et
  `defer r.close();` (`tour.md` l.1522). Le tour dit que les deux « lower to the
  same thing » (l.1543).

### a.3 Deux noms pour une même chose

- **`Shared<T>` et `share new T(…)`.** Le type est `Shared<T>` (`conventions.md` l.99)
  et la construction `share new Point(1.0, 2.0)` (`conventions.md` l.145). `tour.md`
  l.1613-1615 montre aussi `share p` pour un objet existant. *Mesuré* : 275 fichiers
  contiennent `Shared<`, 269 contiennent `share new` (dans `compile_pass`).
- **`await all xs` et `Async::all(xs)`.** Deux écritures qui, selon les tests,
  « lower to the exact same JoinCreate node » : `await all jobs` et
  `await Async::all(list)` (les notes de concurrence les décrivent comme produisant le même nœud). *Mesuré* :
  10 `await all` dans `compile_pass`, 18 occurrences de `Async::all` dans
  `tests/samples` et `docs/public`.
- **Modules ou fonctions.** `conventions.md` l.479 et `tour.md` l.1712-1720
  recommandent d'importer **le module** (`use std::text;`, puis `text::f64ToString(x)`).
  *Mesuré dans `compile_pass`* : 503 imports de types, 92 imports directs de
  fonctions, 2 imports de module. Le corpus fait donc le contraire de la
  recommandation. La stdlib, elle, utilise le module (`io.axle` l.22
  `use std::ffi::libc::fs;` puis `fs::fread`, `math.axle` l.25 `use std::ffi::libm;`).
- **Trois façons de convertir un flottant en entier.** `x as i32` (tronque),
  `x.truncToInt()` (`tour.md` l.1008), `x.floorToInt()` / `x.round()` (l.741).
  `truncToInt` est un doublon de `as`.
- **Deux délimiteurs de chaîne.** `"…"` et `` `…` `` (`tour.md` l.303-305 : « two
  interchangeable spellings »), tous deux avec `${…}`.
- **Trois commentaires de doc.** `//` (tour), `/** … */` (stdlib : `arraylist.axle`
  l.1-28 ; *mesuré* 54 fichiers de samples), `///` (`imports/use_selects_the_module_it_names.axle`
  l.18 ; *mesuré* 29 fichiers). Le tour ne cite aucune forme de doc.

### a.4 Règles qui dépendent du contenu du type

C'est le point que je juge le plus grave pour la DX : le même geste produit
des effets différents selon ce que contient le type, sans que la ligne
l'annonce. La mémoire du projet consigne déjà le principe (« une règle qui
change avec le contenu du type est un défaut », décision du 2026-11-12) ; le
langage ne l'applique pas partout.

- **Copie de struct.** `let b = a;` copie silencieusement un struct de champs
  simples, et refuse (`E0794`) un struct qui contient un tableau, un objet ou un
  `Shared<T>` (`tour.md` l.881-903). Le même `let b = a;` a donc deux effets.
- **Portée de `let`.** `let p = Point { x: 1, y: 2 }; p.x = 5;` est refusé (E0004,
  `tour.md` l.343-344), alors que `let b = new Box(1); b.x = 99;` est accepté
  (`tour.md` l.338-340). Le même mot protège une valeur et pas un objet ; la
  raison est juste (identité), mais elle n'est écrite nulle part au site.
- **Lecture d'un élément.** `var it = items[0]; it.tag = 7;` est refusé (E0799,
  `tour.md` l.352-356). Une lecture d'élément est une copie qui ne se voit pas
  dans la ligne.
- **Largeur des littéraux.** `tour.md` l.785-788 : avec `s : i8`, `s + 100` est un
  `i32` (et `(s + 1) as i8` est requis pour écrire `i8`), mais `u != 255` avec `u : u8`
  prend le type `u8`. Le signe du second opérande décide du type du résultat.
- **Dépassement.** `+` enveloppe à l'exécution (`tour.md` l.643-646), mais une
  constante qui déborde est une erreur (`tour.md` l.410-412). Même opérateur,
  deux règles, séparées par le mot « constante ».
- **Marqueur sur `Shared<T>`.** `tour.md` l.1231-1233 dit qu'une écriture à
  travers un `Shared<T>` exige `mut` sur le paramètre. `tour.md` l.1281-1283 dit
  qu'un `Shared<T>` « takes none » (ne prend aucun marqueur). Les deux sont
  dans le même chapitre. Le corpus suit la première règle :
  `errors/try_with_resources.axle` l.38 (`fn record(mut log : Shared<Log>, …)`) et
  l.57 (`record(mut self.log, self.id)`), `conventions.md` l.322-331
  (`spawn worker(mut c)`).
- **`await` et opérateurs.** `tests/samples/pending_features/codegen_incomplete/spawn_throw_from_synchronized_body.axle`
  l.53 écrit `if (await ok != 42)`. Rien dans la grammaire écrite ne dit si
  `await` lie plus fort que `!=`. Le lecteur doit deviner.
- **Visibilité sans marqueur.** Un membre sans marqueur est privé à sa classe
  (`tour.md` l.1131-1135), mais ouvert dans un `struct` (même page). Deux
  défauts pour deux mots, à apprendre séparément.

### a.5 Codes d'erreur trop génériques

`E0001` est défini par `docs/internal/errors/catalogue.md` l.49 comme « Type
mismatch ». Or le même code est utilisé pour : un handler de `catch` qui ne
produit pas de valeur (`tour.md` l.1433-1434), un intervalle de motif mixte
(`docs/public/language/pattern-matching.md` l.173-175), une affectation de
`null` à un type non nullable (`tests/samples/compile_fail/null_assigned_to_non_nullable.axle`),
et un cast descendant non prouvé (`compile_fail/cast_downcast_unproven.axle`).
*Mesuré* : 174 fichiers de `compile_fail` portent `E0001`. Un code qui couvre
quatre fautes différentes ne guide pas le lecteur ; le message et le correctif
portent alors toute l'information.

### a.6 Annotations : six grammaires pour un même `@`

| Forme | Exemple réel | Fichier |
|---|---|---|
| nom seul | `@vectorize`, `@inline` | 249 et 165 occurrences dans `compile_pass` |
| mot entre parenthèses | `@inline(never)`, `@float(fast)` | `compile_fail/annotations/`, `tour.md` |
| entier positionnel | `@unroll(4)` | `tour.md` l.1790 |
| clé `:` | `@vectorize(width: 4)` | `tour.md` l.1784 |
| clé `=` | `@target(os = windows)`, `@link(symbol = "write")` | `target_declaration_selected_by_os.axle` l.17, `ffi/` |
| liste de noms | `@derive(Eq, ToString)` | `tour.md` l.57 |

Le `:` des arguments nommés (`size: 128`, `tour.md` l.1329) et le `=` des
annotations désignent la même chose (une option nommée) avec deux symboles.
`@inline(sometimes)` est refusé (`compile_fail/annotations/inline_unknown_word.axle`,
E0011) : la grammaire des mots est vérifiée, mais elle n'est pas dite au site.

### a.7 Mots-clés à sens multiples

- **`own`** : paramètre (`fn consume(own p : Point)`), expression (`let c = own a;`,
  `tour.md` l.917), argument (`keep(own b)`). Les trois disent « transfert », c'est
  cohérent, mais le lecteur TypeScript attend `own` comme un qualificatif de
  propriété.
- **`copy`** : expression (`var c = copy a;`) et, pour un lecteur Go, une fonction
  `copy(dst, src)`. Le mot est déjà pris par un autre sens.
- **`drop`** : instruction `drop x;` (fin de vie d'une liaison) et membre `drop()`
  (destructeur). Les deux disent « fin de vie », donc le sens est proche ; la
  forme de membre ne suit pas la règle `fn`.
- **`new`** : un lecteur C++ attend une allocation sur le tas. Le tour dit que
  le compilateur choisit la pile, l'arène, le tas ou `Shared` (
  et `memory.md` l.16-17 : « you write `new T(...)` everywhere »). Le mot décrit
  un choix qu'il ne fait pas.
- **`static`** : mot-clé de membre (`pub static fn`), de champ (`pub static X`),
  de FFI (`pub static extern "C" fn sleep`, `concurrent.axle` l.41). Une méthode
  sans `self` est déjà statique : le mot répète l'absence de `self`.
- **`unzeroed`** : mot contextuel entre `new` et le type (`new unzeroed T[INITIAL_CAPACITY]`,
  `arraylist.axle` l.67, dans un bloc `unsafe`). *Mesuré* : 10 occurrences.

### a.8 Ce qui marche et doit rester

- **Le marqueur au site d'appel.** `reset(mut p)`, `keep(own b)`, `keep(b)` refusé
  (E0798) avec le correctif écrit. Le lecteur sait qu'un appel peut écrire ou
  consommer sans ouvrir la fonction (`ownership/call_site_grants_mirror_the_parameter.axle`).
- **`=>` unique pour les bras.** `tour.md` l.564 et `pattern-matching.md` l.58-59.
- **Les conversions qui disent leur intention.** `i8.from(200)` (nullable),
  `i8.clamp(200)`, `i8.exact(n)`, `x as i8` (tableau à `tour.md` l.773-778).
- **Les arguments nommés** : `Texture::checker(size: 128, cells: 8, a: orange, b: brown)`
  (`tour.md` l.1329), et `E0745` pour un échange de deux labels.
- **Le `!` d'erreur** : une fonction qui peut échouer le dit dans sa signature
  (`tour.md` l.1388-1392). La décision est consignée (« throws keyword retiré,
  `!` partout »). Je ne la remets pas en cause ; je corrige sa forme.
- **`??`, `?.`, et le raffinement de `T | null`** après un test.
- **Le struct literal** : `Point { x, y }`, défauts et `..base` (`tour.md` l.980-1029).
- **Le `match`** exhaustif, `match type T`, les motifs de plage et les gardes.
- **`try`/`catch` typé** : `catch e : IOException` couvre les sous-classes.
- **Les messages** : cinq règles écrites (`docs/internal/errors/README.md` l.8-14 :
  pas de jargon, toujours un conseil, toujours la source).

---

## (b) Principes directeurs (hiérarchisés)

Ordre d'importance pour la DX, du plus au moins structurant.

**P1 — Un symbole, un sens.** Chaque caractère de ponctuation a un rôle que le
lecteur peut deviner sans chercher. `|` n'est plus une union ; `?` ne sert plus
au ternaire ; `&` n'est plus une adresse ; `::` ne désigne que « ce qui est
dans ce nom ». C'est le principe qui coûte le moins à implémenter et qui
apprend le plus.

**P2 — Une sorte de chose, une grammaire.** Les annotations, les arguments
nommés, les champs de struct, les labels et les options ont la même forme :
`nom: valeur`. `=` ne sert qu'à lier une valeur (`let`, `const`, valeur par
défaut de champ).

**P3 — Déclarer une fois.** Le type écrit dans une annotation sert aussi au
`new` : `let b : Box<i32> = new Box(42);`. Les signatures et les champs gardent
leurs types écrits (politique maison, `docs/internal/language.md` l.12), parce
que ce sont les frontières lues par les autres.

**P4 — Le site d'appel dit ce qu'il accorde, et seulement cela.** Un argument
porte `mut` si la fonction écrit à travers lui, `own` si elle le garde, rien si
elle le lit. C'est l'information que le lecteur cherche et que le compilateur
exige. Je le garde tel quel, et je l'étends à `Shared<T>` pour lever
l'ambiguïté de `tour.md` l.1281-1283.

**P5 — Aucune règle ne change avec le contenu d'un type sans que la ligne
le dise.** La copie, la portée de `let` et la largeur d'un littéral doivent
être décidées par le geste écrit (`copy`, `let`/`var`, le type de l'autre
opérande), pas par la liste des champs.

**P6 — Chaque diagnostic est l'insertion d'un mot ou d'un symbole.** Quand le
compilateur refuse, la correction doit être la plus courte possible :
`mut`, `own`, `copy`, `?`, `await`, `var`. Les messages existent déjà
(E0798 « write reset(mut p) ») ; la syntaxe doit les rendre courts.

**P7 — Ce qui est paresseux ou coûteux se voit à l'écriture.** Un `Future` qui
ne s'exécute pas tant qu'on ne l'attend pas doit se signaler. Une copie de
struct doit s'écrire `copy`. Une allocation s'écrit `new`.

**P8 — Pas de cérémonie qui ne porte aucune information.** Un constructeur qui
recopie ses paramètres, une exception qui forwarde son message, un `static`
qui répète l'absence de `self`, un type répété à droite d'un `let` : supprimés.

---

## (b bis) Lentille : les premières trente minutes

Le lecteur qui arrive de TypeScript, Python, Rust, Go ou C++ rencontre ces
pièges dans l'ordre. Chacun pointe vers une proposition de la partie (c).

| Qui arrive de | Ce qu'il attend | Ce qu'Axle fait aujourd'hui | Réponse proposée |
|---|---|---|---|
| TypeScript | `const p = fetch(1)` lance la requête | rien ne tourne avant `await` (`tour.md` l.1631-1634) | C18 : avertissement sur un `Future` jamais attendu |
| TypeScript | `string \| null` est familier | oui, mais `\|` a quatre sens | C1 : `T?` |
| Python | `x = 5` suffit | oui pour une locale, mais `let` ou `var` est obligatoire | déjà bien : garder |
| Python / Go | pas de parenthèses autour de `if` | `if (x)` obligatoire en pratique (7 121 contre 3 dans le corpus) | garder les parenthèses, les dire partout |
| Rust | `Option`, `Result`, `match` | `T \| null`, `! E`, `match` | C1, C2 (`match` gardé) |
| Rust | `mut` est dans le type | `mut` est aussi au site d'appel | garder (P4) : le lecteur Rust voit l'écriture à l'appel |
| Go | `copy(dst, src)` est une fonction | `copy a` est une expression | garder, documenter |
| Go / JS | `a = b` copie une struct | déplacement, copie ou refus selon le contenu | C9 : une seule règle |
| C++ | `new` alloue sur le tas, `delete` libère | `new` peut être pile, arène ou tas | documenter `new` comme « instance à identité » ; le choix de tier reste invisible |
| JS / Java | `throw new Error(…)` | `throw NotFound(path);` | C7 : `throw new` |
| JS / TS | `super(message)` n'est pas écrit | obligatoire dans une exception | C8 |

---

## (c) La syntaxe proposée, construit par construit

Chaque construction donne l'avant, l'après, la justification DX et ce que la
forme dit au compilateur. Les numéros servent de références dans la suite.

### C1 — Type nullable : `T?` remplace `T | null`

**Avant** (`tour.md` l.441 ; `tests/samples/pending_features/codegen_incomplete/match_nullable_enum_with_null.axle` l.14) :
```axle
fn firstValue(b : Box | null) : i32 {
    let found : Box | null = lookup();
    ...
}
```

**Après** :
```axle
fn firstValue(b : Box?) : i32 {
    let found : Box? = lookup();
    ...
}
```

**Justification DX.** Le suffixe `?` se lit en une fois. Il forme une famille
avec `?.` et `??` que le langage a déjà : le lecteur qui les a appris voit
`T?` comme le même geste. `|` retrouve un seul sens : le OU bit à bit et le
motif « ou ». Le TypeScript reste lisible (`string | null` devient `string?`),
et Kotlin, Swift et C# disent déjà `T?`. Un `Shared<T>?` et un `T[]?` se
lisent sans parenthèses.

**Ce que ça dit au compilateur.** `T?` est exactement l'union `T | null`
(même analyse de raffinement). La forme `T | null` est refusée dans les
types avec un correctif : « écrire `T?` ». *Migration* : 320 occurrences de
`| null` dans `tests/samples/`, remplacement mécanique.

### C2 — Erreurs : `!` gardé, void implicite, `catch e : A, B`

**Avant** : deux formes coexistent. `tour.md` l.1489 écrit
`fn risky() : void ! FileNotFoundException, IOException, ParseException { }` ;
`tests/samples/compile_pass/exceptions/ctor_raises_after_object_field.axle` l.41
écrit `fn check(mode : i32) ! Boom {`. Le handler multi-type est `catch e : IOException | ParseException`
(`tour.md` l.1498).

**Après** :
```axle
fn risky() ! FileNotFoundException, IOException, ParseException { }
fn check(mode : i32) ! Boom { ... }
constructor(mode : i32) ! Boom { ... }

fn lookup(path : string) : i32 ! NotFound {       // une valeur : on écrit son type
    ...
}

try { risky(); } catch e : FileNotFoundException, IOException, ParseException { ... }
```

**Justification DX.** Une fonction sans type de retour rend `void`, partout, y
compris avec `!`. Le lecteur ne voit qu'une forme. La liste d'erreurs garde
sa virgule (la même que dans `! A, B`) : `|` quitte les `catch`. Le
`fn main()` sans type (écrit dans `pending_features/codegen_incomplete/nested_class.axle`
l.22) devient légal, et c'est ce que le débutant écrit.

**Ce que ça dit au compilateur.** Le type de retour absent est `void`. La liste
après `!` est un ensemble d'erreurs ; un `catch` qui en nomme plusieurs
attrape leur type commun. Le `!` reste (décision consignée).

*Migration* : quelques dizaines de `: void !` à retirer ; `catch … | …` à
réécrire.

### C3 — Fonctions et méthodes : `fn` partout, statique = sans `self`

**Avant** (`docs/public/language/tour.md` l.1169-1171 ; `ctor_raises_after_object_field.axle` l.16) :
```axle
class Account {
    pub static fn open(owner : string) : Account {
        return new Account(owner, 0);
    }
    drop() {
        self.balance = 0;
    }
}
```

**Après** :
```axle
class Account {
    pub fn open(owner : string) : Account {     // pas de `self` : statique
        return new Account(owner, 0);
    }
    fn drop(mut self) {
        self.balance = 0;
    }
}

let a : Account = Account::open("alice");       // appel inchangé
```

**Justification DX.** Une méthode sans `self` est statique. Le mot `static`
répète une absence que la signature montre déjà. `drop` suit la règle
`fn` (un destructeur est une méthode, et son receveur se marque comme les
autres). *Mesuré* : 55 `static fn` et 53 `pub static` dans les samples.

**Ce que ça dit au compilateur.** Un membre de classe sans `self` est une
fonction statique appelée par `::`. Un `drop` sans marqueur reçoit un `self`
en lecture seule, et ne peut écrire qu'avec `mut self`, comme n'importe quelle
méthode.

### C4 — Constantes : `const` au fichier et dans la classe

**Avant** (`tour.md` l.1151) :
```axle
class Account {
    pub static MAX_OVERDRAFT : i64 = 500;
}
let limit : i64 = Account::MAX_OVERDRAFT;
```

**Après** :
```axle
class Account {
    pub const MAX_OVERDRAFT : i64 = 500;
}
let limit : i64 = Account::MAX_OVERDRAFT;
```

**Justification DX.** Une constante, c'est `const`, au fichier comme dans la
classe. Le lecteur n'apprend qu'un mot. La lecture `Account::MAX_OVERDRAFT`
ne change pas. Le même mot désigne la même chose à deux niveaux.

**Ce que ça dit au compilateur.** Une `const` de classe est une constante
de classe, sans emplacement par instance ; son initialiseur est une
expression constante (même grammaire que la `const` du fichier, `tour.md`
l.1186-1188). *Migration* : 53 `pub static` à remplacer.

### C5 — Champs de classe : `let` et `var`, comme les variables

**Avant** (`tour.md` l.1153-1157) :
```axle
class Account {
    pub owner       : string,
    pub(crate) tag  : i64,
    balance         : i64 = 0,
    readonly id     : i64,
}
```

**Après** :
```axle
class Account {
    pub let owner : string;
    pub(crate) let tag : i64;
    var balance : i64 = 0;
    let id : i64;                // écrit une fois, dans un constructeur
}
```

**Justification DX.** Le lecteur qui connaît `let` et `var` pour les variables
sait lire un champ : `let` ne se réaffecte pas, `var` peut changer. Le mot
`readonly` (5 occurrences) disparaît, et la règle « seulement dans le
constructeur » devient celle de `let`. La visibilité se place devant le mot,
comme aujourd'hui.

**Ce que ça dit au compilateur.** Un champ `let` est écrit une fois, dans un
constructeur ou un initialiseur ; un champ `var` est modifiable depuis un
`mut self`. Un champ sans mot-clé est une erreur, avec le correctif « écrire
`let` ou `var` ».

**Coût, à arbitrer.** Aujourd'hui un champ sans marqueur est modifiable
depuis un `mut self` ; `mut self` apparaît 364 fois dans `tests/samples/`.
Chaque champ écrit dans une méthode `mut self` doit recevoir `var`. C'est la
migration la plus lourde de cette proposition (ordre de grandeur : quelques
centaines de champs ; non mesuré précisément). Le gain est une seule règle de
mutabilité, et une lecture immédiate de chaque champ.

### C6 — Constructeur primaire, et constructeurs surchargés

**Avant** (forme illustrative : `oop/class_field_default.axle` écrit `pub(file) n : i32 = 5;` puis un constructeur qui recopie ; le fragment ci-dessous est réduit) :
```axle
class Node {
    pub(file) n : i32 = 5;
    constructor(n : i32) {
        self.n = n;
    }
}
```

**Après** :
```axle
class Node(pub var n : i32 = 5) {
}
```
et, quand il faut une seconde forme :
```axle
class Node(pub var n : i32 = 5) {
    constructor(name : string) {          // un constructeur de plus
        self.n = name.length;
    }
}
```

**Justification DX.** Un paramètre de constructeur primaire est un champ, et
son nom suffit. Le constructeur qui ne fait que recopier ses paramètres
disparaît : 1 338 constructeurs dans les samples, dont au moins 155 d'une
ligne (*mesuré par motif*). Les surcharges gardent `constructor`, comme
aujourd'hui (`tour.md` l.92-115).

**Ce que ça dit au compilateur.** Un paramètre primaire sans `pub` est un
champ privé `let`, avec `pub var` ou `pub let` pour l'exposer. Les
initialiseurs de champs et le corps voient les paramètres primaires. La règle
E0740 (un champ de type référence doit être écrit sur tout chemin) reste
vraie : le constructeur primaire écrit tous ses champs.

### C7 — Construction : `new` pour toute instance à identité, et inférence des arguments de type

**Avant** (`tour.md` l.1440 pour `new ArrayList<i32>()` ; `throw Boom();` dans `tests/samples/pending_features/codegen_incomplete/spawn_throw_from_synchronized_body.axle`) :
```axle
let xs : ArrayList<i32> = new ArrayList<i32>();
throw NotFound(path);
throw Boom();
```

**Après** :
```axle
let xs : ArrayList<i32> = new ArrayList();   // arguments de type pris de l'annotation
throw new NotFound(path);
throw new Boom();
```

**Justification DX.** `new` désigne une instance qui a une identité : une
classe, une exception. Une exception est une classe, donc elle s'écrit comme
une classe. Le lecteur de Java, C# ou JavaScript écrit `throw new` sans y
penser. L'inférence depuis l'annotation supprime 282 répétitions mesurées.

**Ce que ça dit au compilateur.** Quand le type attendu est connu (un `let`
annoté, un paramètre), les arguments de type d'un `new G(…)` sont tirés de
ce type. Sans annotation, `new G<T>(…)` reste obligatoire. Une exception
construite sans `new` devient une erreur, avec le correctif « écrire
`new` ».

*Migration* : 249 `throw X(` à réécrire ; mécanique. Option : garder `throw X(…)`
comme forme propre à l'exception. Je ne la recommande pas : c'est une seconde
règle pour un même geste.

### C8 — Exceptions : message calculé, pas de `super` à écrire

**Avant** (`tour.md` l.1467-1473) :
```axle
exception NotFound {
    path : string,
    constructor(path : string) {
        super("not found: " + path);
        self.path = path;
    }
}
```

**Après** :
```axle
exception NotFound(path : string) {
    message = "not found: ${path}";
}

exception Boom {}                 // hérite (message : string) d'Exception
```

**Justification DX.** Le message est une valeur calculée à partir des données :
un champ initialisé, la même règle que `var balance : i64 = 0`. `super(…)` n'a
plus à être écrit. `exception Boom {}` marche sans rien d'autre
(`tests/samples/compile_pass/errors/try_with_resources.axle` l.20 le fait
déjà avec un constructeur ; la forme sans constructeur est la même au niveau
de la base).

**Ce que ça dit au compilateur.** Une exception sans constructeur déclaré
reçoit le constructeur de sa base (`(message : string)` pour `Exception`).
Un initialiseur de `message` voit les paramètres primaires.

### C9 — Copie et déplacement de struct : une règle écrite au site

C'est la proposition la plus contestée. Je la défends, et je donne l'alternative.

**Avant** (`tour.md` l.881-903) :
```axle
let b = a;                  // copie : tous les champs sont simples
let c = a;                  // refus E0794 si a contient un tableau
var d = copy a;            // copie écrite
let e = own a;             // transfert, a est morte
```

**Après (recommandé)** :
```axle
let b = copy a;            // copie, toujours écrite
let c = a;                 // déplacement, pour tout struct : a n'est plus lisible
```
Lire `a` après `let c = a;` est l'erreur de flux existante (E0501), déjà
calculée par le treillis de flux (`tour.md` l.881-903 et
`docs/internal/memory/ownership/flow-lattice.md`).

**Alternative (coût visible).** Garder la copie implicite pour les structs
simples, et exiger `copy` pour les structs qui contiennent un tableau, un
objet ou un `Shared<T>`. C'est aujourd'hui le cas, et c'est la règle que la
mémoire du projet refuse : elle change avec le contenu du type.

**Justification DX.** Une seule règle : `let b = a;` ne duplique jamais.
`copy` est le seul geste qui duplique, il se voit dans la ligne, et il se
cherche dans le code. Le lecteur Rust retrouve le déplacement ; le lecteur
Swift ou C# perd la copie implicite, et l'apprend en une erreur (E0501) qui
dit « écrire `copy a` ».

**Ce que ça dit au compilateur.** Une affectation de struct est un
déplacement, sauf `copy`. Le flux refuse toute lecture après déplacement. Une
copie `copy` duplique tableaux et chaînes, clone les objets via leur
`clone()`, partage les `Shared<T>` (règle existante, `tour.md` l.922-926).

**Coût.** Les structs de calcul (vecteurs, couleurs) demandent `copy` à
chaque affectation : c'est lourd et lisible. C'est le prix d'une règle sans
exception. `var c = copy a;` existe déjà ; le changement est de rendre
`let b = a;` un déplacement.

### C10 — Marqueurs d'appel : garder la règle, et l'étendre à `Shared<T>`

**Avant** (`tour.md` l.1237-1247 ; `ownership/call_site_grants_mirror_the_parameter.axle`) :
```axle
reset(mut p);          // ✓
keep(own b);           // ✓
// reset(p);           // E0798 : écrire reset(mut p)
```
et `errors/try_with_resources.axle` l.38 pour `Shared<T>`.

**Après** (inchangé dans la forme, règle unique) :
```axle
fn record(mut log : Shared<Log>, id : i32) { ... }   // écrit à travers log : mut
fn peek(log : Shared<Log>) : i32 { ... }             // lit : rien
fn keep(own log : Shared<Log>) { ... }              // garde : own
record(mut shared, 3);
peek(shared);
keep(own shared);
```
Une seule phrase de doc : « le marqueur suit le paramètre, y compris pour
`Shared<T>` ».

**Justification DX.** Lire un appel dit ce qu'il peut écrire ou consommer. C'est
l'information que le lecteur cherche avant d'ouvrir la fonction. Les mots sont
déjà là (`mut`, `own`), et leur place (devant l'argument) est la bonne.

**Ce que ça dit au compilateur.** Un paramètre `mut` exige `mut` à
l'appel ; un `own` exige `own` ; un paramètre de lecture n'accepte aucun
marqueur. Pour `Shared<T>`, la règle est la même : l'écriture à travers le
paramètre exige `mut`. La phrase « Shared takes none » (`tour.md` l.1282) est
remplacée par cette règle.

### C11 — Choisir une valeur : `match`, plus de ternaire

**Avant** (`tour.md` l.719 ; `creeper_shape_destructure_from_match.axle` l.48) :
```axle
let level : i32 = lum > 0.5 ? 7 : 3;
return skin + face + (flashing ? 1 : 0);
```

**Après** :
```axle
let level : i32 = match lum > 0.5 { true => 7, false => 3 };
return skin + face + match flashing { true => 1, false => 0 };
```

**Justification DX.** Le style de la maison préfère déjà
`match c { true => A, false => B }` à `if`/`else` (mémoire du projet). Le
ternaire est une seconde façon, sans gain : il est le seul `?` qui n'est pas
`?.` ni `??`. Libérer `?` clarifie toute la famille nullable.

**Ce que ça dit au compilateur.** Un `match` sur `bool` est exhaustif par
construction (deux bras). *Migration* : 39 fichiers.

### C12 — Littéraux : le type de l'autre opérande, signé ou non

**Avant** (`tour.md` l.785-788) :
```axle
fn main() : i32 {
    let s : i8 = 3;
    let a = s + 100;          // i32 : 103
    let t : i8 = (s + 1) as i8;
    let u : u8 = 250;
    let b = u + 10;           // u8 : enveloppe à 4
    return 0;
}
```

**Après** :
```axle
let s : i8 = 3;
let a : i8 = s + 100;        // 103 : tient dans i8, aucun débordement
let w : i8 = s + 125;        // 128 : enveloppe à -128 à l'exécution
let t : i8 = s + 1;          // compile sans cast
let u : u8 = 250;
let b : u8 = u + 10;         // u8 : 4
```
Un littéral hors de l'intervalle de l'autre opérande est une erreur de
compilation (comme `let x : u8 = 300;`, `tour.md` l.222-223).

**Justification DX.** Un littéral n'a pas de signe. Son type vient de ce
qu'il rencontre, comme aujourd'hui pour les entiers non signés. La même
expression donne le même type quel que soit le signe.

**Ce que ça dit au compilateur.** La règle de largeur s'applique aux deux
signes. L'enveloppement reste celui de `+` à l'exécution (règle existante,
`tour.md` l.643-646). *Migration* : les expressions qui écrivent `as i8` pour
compenser ; mesuré à la lecture, non compté.

### C13 — Bornes d'entiers : `i32 in 0..N`

**Avant** (`tour.md` l.249 et l.254) :
```axle
fn shifted(day : i32<0..7>) : i32 { ... }
var level : i32<0..10> = 4;
```

**Après** :
```axle
fn shifted(day : i32 in 0..7) : i32 { ... }
var level : i32 in 0..10 = 4;
let window : i32 in 0..=27 = 27;     // borne incluse
```

**Justification DX.** `i32<…>` se lit comme un paramètre de type, et Axle
en a déjà beaucoup (`Box<T>`, `ptr<T>`, `Future<T>`). `in` se lit « dans la
fenêtre », et la forme ressemble à la boucle `for (i of 0..N)`. *Mesuré* :
33 fichiers de samples portent une borne.

**Ce que ça dit au compilateur.** Une fenêtre est un type, et la preuve est
la même qu'aujourd'hui (E0820 pour un stockage non prouvé, E0821 pour le
cast). `in` est un mot contextuel.

### C14 — Chaînes : un seul délimiteur, interpolation d'abord

**Avant** (`tour.md` l.307-314 ; `strings/backtick_template.axle` l.7-8) :
```axle
let greeting : string = `Hello, ` + name + `!`;
println(`the answer is ${n}`);
```

**Après** :
```axle
let greeting : string = "Hello, ${name}!";
println("the answer is ${n}");
println("tous les mots,
sur deux lignes");          // une chaîne peut couvrir plusieurs lignes
```
Le `+` de chaîne reste (`"a" + b`), mais l'interpolation est la forme
recommandée.

**Justification DX.** Deux délimiteurs pour le même lexème n'apportent qu'un
choix à faire. Un seul délimiteur, avec retour à la ligne autorisé, couvre
les deux cas. `${…}` est déjà la forme du langage.

**Ce que ça dit au compilateur.** Un seul lexème de chaîne, `${…}` résolu par
le parseur (comme aujourd'hui).

### C15 — Imports : le nom direct, `as` pour renommer, pas de module-espace de noms

**Avant** (`tour.md` l.1685-1727 ; `tests/samples/compile_pass/imports/use_selects_the_module_it_names.axle` l.15-16) :
```axle
use std::text;
let s : string = text::f64ToString(2.0);

use std::io::InputStream;
use std::sys::exit as quit;
```

**Après** :
```axle
use std::text::{f64ToString};
let s : string = f64ToString(2.0);

use std::io::InputStream;
use std::sys::exit as quit;
use std::collections::ArrayList as List;     // `as` renomme types et fonctions
```

**Justification DX.** Un seul style est vu dans le corpus : 92 imports directs
de fonctions, 2 imports de module (*mesuré*), contre une recommandation
contraire. Le nom direct, avec `as` pour lever les collisions, suffit à
apprendre la règle. Le chemin complet est obligatoire : la forme courte
`use std::math;` (qui est refusée, E0014, quand elle est ambiguë) disparaît.

**Arbitrage honnête.** La stdlib utilise les espaces de noms FFI
(`fs::fread`, `io.axle` l.22 ; `libm::sqrt`, `math.axle` l.25). Deux choix :
(1) les convertir en noms directs (`use std::ffi::libc::fs::{fread, fseek}`),
ce qui est le plus cohérent ; (2) garder `use … ;` comme espace de noms pour
les seuls modules `std::ffi`, ce qui crée une seconde règle. Je recommande (1).

**Ce que ça dit au compilateur.** Un `use` nomme un symbole ; `as` le renomme.
Le résolveur n'a plus de cas « module importé par son nom court ».

### C16 — Tuples sans étiquettes : un groupe nommé est une `struct`

**Avant** (`tests/samples/compile_pass/tuples/named_elements.axle` l.13, `tour.md` l.843-869) :
```axle
fn clientSize() : (w: i32, h: i32) { return (1280, 720); }
let size = clientSize();
return size.w;
```

**Après** :
```axle
struct Size { w : i32, h : i32 }
fn clientSize() : Size { return Size { w: 1280, h: 720 }; }
let size = clientSize();
return size.w;
```
Les tuples gardent `(i32, i32)` et `size.0`, `size.1`, comme aujourd'hui.

**Justification DX.** Un nom qui n'est pas dans le type est une troisième
sorte de nom : ni champ, ni paramètre, ni label. Le sample `named_elements.axle`
existe pour garder une règle subtile (« un label n'est pas dans le type »),
ce qui est le signe qu'elle coûte. Une `struct` a un nom, des méthodes, un
`copy`, et un type qui dit ce qu'il est.

**Ce que ça dit au compilateur.** Un tuple est un type structurel sans nom.

### C17 — Annotations : une grammaire, `nom: valeur`

**Avant** (*mesuré* : 45 annotations avec `=`, 3 avec `:`) :
```axle
@link(symbol = "write")
extern "C" fn libc_write(...) : i64;

@target(os = windows)
fn pick() : i32 { ... }

@vectorize(width: 4)
for (i of 0..n) { ... }
```

**Après** :
```axle
@link(symbol: "write")
extern "C" fn libc_write(...) : i64;

@target(os: windows)
fn pick() : i32 { ... }

@vectorize(width: 4)           // une option nommée
@vectorize(disable)            // un mot
@unroll(4)                     // une valeur positionnelle
@derive(Eq, ToString)          // une liste de noms
@inline(never)
```
Règle : `@nom` seul ; `@nom(valeur)` pour un mot ou une valeur ;
`@nom(clé: valeur, …)` pour des options nommées ; `=` n'est plus une option.

**Justification DX.** `nom: valeur` est déjà la forme des arguments nommés
(`size: 128`), des littéraux de struct (`Point { x: 1 }`) et des labels de
motif. Le lecteur n'apprend qu'un seul séparateur pour « une option ». Un seul
parseur d'annotation suffit.

**Ce que ça dit au compilateur.** Les annotations sont typées par leur
nom : `@target` attend `os`, `@link` attend `symbol`, `@vectorize` attend
`width` ou `disable`. Une clé inconnue a le correctif « la clé attendue est
`symbol` ». *Migration* : 45 `=` dans les samples.

### C18 — Concurrence : `await` unaire, `await all` unique, `Future` non attendu signalé

**Avant** (`tests/samples/pending_features/codegen_incomplete/spawn_throw_from_synchronized_body.axle` l.53 ; `concurrency/await_all_basic.axle` l.7, l.12 ; `tour.md` l.1616-1627) :
```axle
if (await ok != 42) { ... }                       // précédence incertaine
let results : i32[] = await all [ worker(1), worker(2) ];
let results2 : i32[] = await Async::all(list);     // même nœud
await Async::sleep(1);
let f : Future<i32> = fetch(1);                   // rien ne tourne
```

**Après** :
```axle
if ((await ok) != 42) { ... }            // `await` lie plus fort que `!=`
if (await ok != 42) { ... }              // le même sens, écrit comme on le lit
let results : i32[] = await all [worker(1), worker(2)];
await sleep(1);                           // `sleep` est une `async fn` de std::time
let f : Future<i32> = fetch(1);           // diagnostic : « fetch(1) ne s'exécute pas tant qu'il n'est pas attendu »
let v : i32 = await f;
```

**Justification DX.** `await` est un préfixe, comme `-` et `!`, donc il lie
plus fort que tout opérateur binaire : `await ok != 42` se lit `(await ok) != 42`,
ce que le lecteur attend. Une seule forme de jointure (`await all`) : la
façade `Async::all` disparaît. Un `Future` jamais consommé (ni `await`, ni
`join`, ni passé à `spawn`) est signalé : la règle paresseuse (`tour.md`
l.1631-1634) reste, mais elle se voit. Cette règle est la seule qui fait
passer un lecteur TypeScript de « ça ne tourne pas » à « je comprends ».

**Ce que ça dit au compilateur.** `await` est une expression unaire de
priorité maximale ; un `Future` sans consommateur est une valeur morte, et
la vérification de flux (déjà présente pour `Future`, E0767 pour les attentes qui parkent) la
détecte. Pour `spawn`, la tâche démarre à l'appel ; pour `async fn`,
l'appel ne fait rien tant qu'il n'est pas attendu.

### C19 — Ressources : `try (…)` est un sucre de `defer`, documenté une fois

**Avant** (`tests/samples/compile_pass/errors/try_with_resources.axle` l.76 ; `tour.md` l.1517-1525) :
```axle
try (a : Res = new Res(log, 1)) { ... }
let r = new BufferedReader(...); defer r.close();
```

**Après** : inchangé dans la forme, une seule phrase de règle :
« un type `Closeable` est fermé sur tout chemin qui termine sa vie ; `try (x : T = init) { }`
le fait pour un bloc, `defer x.close();` pour le reste ». Le compilateur
refuse (E0511) un `Closeable` non fermé.

**Justification DX.** Les deux formes lisent la portée différemment : `try (…)`
dit « ces ressources existent dans ce bloc », `defer` dit « à la sortie de ce
bloc ». Je garde les deux, parce que chacune a un usage net, et je refuse
qu'elles aient deux sémantiques.

**Ce que ça dit au compilateur.** Même lowering, même E0511. Ce choix est le
plus facile à revenir sur (retirer `try (…)` est mécanique, 28 occurrences).

### C20 — Adresses : `addressOf(place)`, `&` reste le ET

**Avant** (`tests/samples/compile_pass/ffi/c_function_pointer_callback.axle` l.32) :
```axle
qsort((&xs[0]) as ptr, 4, 4, cmpI32);
```

**Après** :
```axle
unsafe {
    qsort(addressOf(xs[0]), 4, 4, cmpI32);
}
```

**Justification DX.** `&` a déjà un sens dans `tour.md` l.674 (ET bit à bit).
Une adresse est rare, et elle n'existe que dans `unsafe` : elle reçoit un nom
qui dit ce qu'elle fait.

**Ce que ça dit au compilateur.** `addressOf` prend une place (locale, élément,
champ), n'existe que dans `unsafe`, et rend un `ptr`. Le `as ptr` disparaît
parce que le type de retour suffit.

### C21 — Commentaires : `//` et `///`, plus `/** */`

**Avant** : `/** … */` (stdlib : `arraylist.axle` l.1-28, `lang.axle` l.1-35 ;
*mesuré* 54 fichiers de samples) et `///` (`use_selects_the_module_it_names.axle` l.18 ;
*mesuré* 29 fichiers).

**Après** :
```axle
/// Le nombre d'éléments stockés. Une seule forme de doc, lue par l'éditeur.
pub fn size(self) : i64 { ... }
```
et `/* … */` reste pour le bloc de commentaire ordinaire, si besoin.

**Justification DX.** Une doc se reconnaît à trois barres ; l'éditeur la lit
sans ambiguïté. `/** */` alourdit la lecture (une étoile sur chaque ligne de
la stdlib).

**Ce que ça dit au compilateur.** `///` attache de la doc à l'élément suivant.
Le lexeur n'a plus à traiter `/** */` à part (aujourd'hui le lexeur saute ces
blocs et les relit, `docs/internal/frontend/README.md` l.46).

### C22 — `Shared<T>` : le type nomme le résultat, `share` nomme le geste

**Avant** (`conventions.md` l.144-146 ; la forme `share p` d'un objet existant n'est pas revérifiée ici) :
```axle
fn sharedPoint() : Shared<Point> { return share new Point(1.0, 2.0); }
let s : Shared<Counter> = share new Counter();
let t = share p;               // p existant
```

**Après** : inchangé pour l'essentiel.
```axle
fn sharedPoint() : Shared<Point> { return share new Point(1.0, 2.0); }
let s : Shared<Counter> = share new Counter();
let t : Shared<Point> = share p;          // p est un objet possédé
```
Les verbes `unshare`, `downgrade`, `upgrade` restent des fonctions du type.

**Justification DX.** Le geste `share` est écrit une fois, à la conversion. Le
type `Shared<T>` dit ce qu'on obtient. La forme `share p` gagne son type écrit.

**Ce que ça dit au compilateur.** `share` prend un objet possédé ou une
construction ; il produit un `Shared<T>` dont le compteur est atomique si un
autre fil peut l'atteindre (règle existante, `memory.md` l.114-118).

### C23 — Visibilité : la même échelle, sans `readonly` ni `static`

**Avant** (`tour.md` l.1113-1119 et l.1144-1146) : `pub`, `pub(file)`,
`pub(crate)`, `pub(derived)`, plus `static` et `readonly` comme modificateurs
de membre.

**Après** : la même échelle, `pub` placé devant `let`/`var`/`fn`/`const`.
```axle
pub(file) let cache : i64;
pub var hits : i64 = 0;
pub fn errorRate(self) : f64 { ... }
pub const LIMIT : i64 = 10;
```
La règle du défaut sans marqueur (privé dans une classe, ouvert dans une
struct) reste, parce que la struct est un état : je l'écris dans la table de
cohérence (d), et je n'en fais pas une seconde règle.

### C24 — Ce que je garde à l'identique

Pour éviter de réécrire ce qui marche :

- `fn f(x : T) : R ! E { … }` ; `try`/`catch`/`finally` ; `catch e { … }` et
  `expr catch e { … };`.
- `match` avec bras `=>`, gardes `if`, motifs de plage et d'alternative,
  `match type T`, `when T : Trait { … }`, `<T : A + B>`.
- `for (i of 0..n)`, `for (i of 0..=n)`, `for (v of xs)`, `while (c) { }`, `do { } while (c);`.
- `if (c) { … }` avec parenthèses ; `match x { … }` sans parenthèses.
- `mut self`, `own self`, `self`, les marqueurs d'appel (C10).
- `T.from`, `T.clamp`, `T.exact`, `x as T`, `is`, `!is`.
- `struct` literal, défauts, `..base`, raccourci `Point { x, y }`.
- `spawn f(args)`, `Thread::run(f, args)`, `t.join()`, `t.timeout(ms)`, `synchronized (x) { }`.
- `use crate::…` pour le projet (même forme que `std::`).
- `extern "C" fn`, `ptr<T>`, `unsafe { }`.
- `drop x;` (instruction de fin de vie).
- `defer`, `try (x : T = init)` (C19).

---

## (d) Table de cohérence : ce qui s'écrit pareil partout

| Concept | Forme partout | Exceptions (justifiées) |
|---|---|---|
| Marqueur de passage | `mut` / `own` / rien, devant l'argument, au site d'appel **et** dans la signature | aucune |
| Option nommée | `nom: valeur` : argument, littéral de struct, label de motif, annotation | aucune |
| Liaison | `=` : `let`, `var`, `const`, valeur par défaut de champ et de paramètre | aucune |
| Type | `: T` : paramètre, retour, champ, `let` | aucune |
| Erreur | `! E1, E2` après le retour ; `catch e : E1, E2` | le `!` de la signature remplace `throws` (décision consignée) |
| Nullable | `T?`, `?.`, `??`, `??=`, `null` | aucune |
| Flèche | `=>` : bras de `match`, lambda, type de fonction | trois usages, tous « va vers » |
| Chemin | `::` : module, type, variante, membre statique | la casse désambiguïse (`Type::`, `module::`) |
| Instance | `new C(…)` : toute classe, toute exception | `Type(…)` pour une variante d'enum (valeur, pas identité) |
| Littéral de struct | `T { … }` | aucune |
| Membre de classe | `let` / `var` / `fn` / `const` | aucune |
| Fonction | `fn` : libre, méthode, destructeur, méthode de trait | aucune |
| Visibilité | `pub`, `pub(file)`, `pub(crate)`, `pub(derived)` devant le mot | le défaut dépend de la forme (classe fermée, struct ouverte) |
| Annotation | `@nom`, `@nom(valeur)`, `@nom(clé: valeur)` | aucune |
| Parenthèses de tête de contrôle | `if (c)`, `while (c)`, `for (x of xs)` | `match x { }` (la tête est un sujet) |
| Doc | `///` | `//` ordinaire |
| Chaîne | `"…"`, `${…}`, multi-ligne | aucune |
| Asynchrone | `async fn` ; `spawn f()` ; `await e` (unaire) ; `await all xs` | aucune |
| Bornes | `T in a..b`, `T in a..=b` | aucune |

---

## (e) Ce que je supprime et ce que j'ajoute

### Supprimé

- `T | null` (C1) : remplacé par `T?`.
- `i32<0..28>` (C13) : remplacé par `i32 in 0..28`.
- Le ternaire `c ? a : b` (C11).
- Le mot `static` (C3) ; `pub static X` devient `const` (C4).
- Le mot `readonly` (C5).
- Les étiquettes de tuple `(w: i32, h: i32)` (C16).
- `super(message)` dans les exceptions (C8).
- La forme courte d'import `use std::math;` et l'import de module (C15).
- La délimitation par `` ` `` (C14).
- `/** … */` comme doc (C21).
- `Async::all(xs)` (C18) : `await all xs` reste.
- `truncToInt()` (doublon de `as`, `tour.md` l.1008).
- `&` comme adresse (C20), remplacé par `addressOf`.
- L'union de `catch` avec `|` (C2) : remplacée par `,`.
- Le `: void` obligatoire dans la doc de `tour.md` l.1489 : void est implicite.
- `drop()` sans `fn` (C3).
- `try (…)` **en double** avec `defer` : gardé comme sucre, documenté une fois (C19).

### Ajouté

- Le constructeur primaire `class C(pub x : T)` (C6).
- L'inférence des arguments de type depuis l'annotation : `new G(…)` (C7).
- `throw new E(…)` (C7).
- Le message calculé d'une exception : `message = "…${x}"` (C8).
- L'avertissement sur un `Future` jamais attendu (C18).
- `copy a` pour toute copie de struct, et `let b = a;` comme déplacement (C9).
- `let` et `var` pour les champs de classe (C5).
- Les bornes `in` (C13).
- `addressOf(place)` en `unsafe` (C20).
- La grammaire d'annotation unique (C17).
- `as` pour renommer un type, et pas seulement une fonction (C15).

---

## (f) Risques, objections et coût d'implémentation

### Objections, avec la réponse

**1. « `T | null` est la forme TypeScript, et les débutants la connaissent. »**
Vrai. Le coût est réel pour le lecteur TS. Je le paye pour libérer `|` de sa
quatrième signification : le OU bit à bit, le motif « ou » et l'union sont
trois usages que le langage n'a pas besoin de confondre avec une union de
types (Axle n'a pas d'union générale).

**2. « Retirer `mut` et `own` au site d'appel, c'est moins de cérémonie. »**
C'est la tentation la plus forte, et la plus mauvaise. Le marqueur est
l'information qui permet au lecteur de savoir qu'un appel peut écrire ou
consommer, et le compilateur l'exige (E0283, E0795, E0798). Le supprimer
gagnerait un mot par appel et perdrait la lecture de chaque appel. Je le
garde.

**3. « La copie de struct devrait rester implicite, comme en Swift ou C#. »**
La règle implicite existe déjà et elle change avec le contenu (E0794). Je
propose une règle unique : `copy` pour dupliquer, déplacement pour
`let b = a;`. Le coût est réel pour les structs de calcul. Si l'on tient à la
copie implicite, il faut accepter qu'un `let b = a;` duplique un tableau,
c'est-à-dire un coût caché : c'est le contraire de la règle consignée.

**4. « `let` par défaut pour les champs, c'est une migration lourde. »**
Oui. C'est la migration la plus lourde de cette proposition. Elle est
optionnelle : on peut garder le champ sans mot-clé modifiable depuis `mut self`
et ne retirer que `readonly` (qui devient `let`). Je recommande la règle
complète, parce qu'elle s'enseigne en une phrase.

**5. « Le constructeur primaire, c'est une forme de plus. »**
Il remplace une forme (le constructeur qui recopie) par une autre plus courte.
Le coût est dans le sema : il faut synthétiser un constructeur et faire
passer les paramètres aux initialiseurs. Le mécanisme existe déjà pour les
initialiseurs de champs (`tour.md` l.1175-1181) et pour le `super(…)`.

**6. « Les modules servent à voir d'où vient une fonction. »**
Vrai pour `text::f64ToString(x)`. La stdlib s'en sert. Mon arbitrage (C15) :
le nom direct avec `as` ; les espaces de noms FFI deviennent des imports
directs. Le lecteur voit l'origine dans le `use` du haut du fichier, une
seule fois, au lieu de la voir à chaque appel. C'est une perte de lisibilité
à l'appel que j'accepte.

**7. « `throw X(…)` est plus court et la doc le dit déjà. »**
Mesuré : 249 `throw X(` contre 2 `throw new`. Le corpus a fait ce choix. Je
propose `throw new` pour l'uniformité (une règle `new` pour toute instance),
et j'accepte que la migration soit mécanique (249 lignes).

**8. « `await` unaire va entrer en conflit avec la chaîne `await f(x).y`. »**
La précédence se fixe : `await` est un préfixe, et le postfixe (`.y`, `(x)`)
lie plus fort, comme pour `-` et `!` aujourd'hui. `await f(x).y` se lit
`await (f(x).y)`, ce qui est juste si `y` est un champ d'un `Future` consommé
(cas rare). Un test de grammaire le verrouille.

**9. « Le ternaire est pratique pour les expressions courtes. »**
Il l'est, et `match` sur `bool` est seulement plus long de trois mots. La
mémoire du projet tranche : le style maison est `match`. Le gain est de
libérer `?`.

### Coût d'implémentation (ordre de grandeur, sans mesure)

| Changement | Lieu | Coût |
|---|---|---|
| `T?` remplace `T \| null` | parseur des types, alias de la forme nullable | faible |
| Bornes `in` | parseur des types | faible |
| `throw new`, `new` inféré | parseur, inférence bidirectionnelle des arguments de type | moyen |
| Constructeur primaire, `message =` | parseur de classe et d'exception, sema (synthèse du constructeur) | moyen |
| `let`/`var` pour les champs | sema (E0004 généralisé aux champs), migration | moyen ; migration lourde |
| `let b = a;` déplacement de struct | treillis de flux (E0501), lowering de copie | élevé : touche chaque affectation de struct |
| Littéral typé par l'autre opérande | sema (règle de largeur) | moyen ; IR changée pour les cas signés |
| `await` unaire, avertissement de `Future` | parseur, analyse de flux | faible à moyen |
| Annotations `nom: valeur` | parseur d'annotations | faible |
| Retrait du ternaire | parseur | faible |
| Imports directs, `as` sur les types | résolveur | moyen ; stdlib à réécrire (`fs::`, `libm::`) |
| `addressOf` | sema (unsafe) | faible |
| `///` seule doc | lexeur | faible |

Pour les samples : la plupart des changements sont mécaniques. Le plus
dangereux est la copie de struct (C9), parce qu'elle change le sens d'un
`let` sans changer sa forme écrite : il faut une campagne de samples qui
vérifie que chaque `let b = a;` est remplacé par `copy` ou par un
déplacement.

---

## (g) Top 10 des changements, par ordre d'impact

1. **`|` libéré : `T?` pour le nullable, `catch e : A, B` pour les unions.** Supprime le symbole le plus surchargé ; une seule famille `?`, `?.`, `??`. (C1, C2)
2. **Constructeur primaire et exceptions sans `super(message)`.** Supprime la cérémonie la plus visible : 1 338 constructeurs, 155 d'une ligne, 41 `super(message)`. (C6, C8)
3. **Copie de struct explicite, déplacement pour `let b = a;`.** Une seule règle, indépendante du contenu du type ; la plus coûteuse et la plus importante pour la DX. (C9)
4. **Champs `let`/`var`, `static` et `readonly` retirés, méthode sans `self` = statique.** Un seul vocabulaire pour la mutabilité, locale ou champ. (C3, C4, C5)
5. **`new` pour toute instance, `throw new`, arguments de type tirés de l'annotation.** Supprime 282 répétitions et aligne les exceptions sur les classes. (C7)
6. **Un style d'import : nom direct, `as` pour renommer.** Supprime deux formes et la forme courte ambiguë (92 imports directs contre 2 de module). (C15)
7. **Une grammaire d'annotations : `@nom(clé: valeur)`.** Supprime `=` dans les annotations et les six formes. (C17)
8. **Le ternaire retiré : `match` pour choisir une valeur.** Supprime une seconde façon de choisir, et libère `?`. (C11)
9. **`await` unaire, `await all` seul, avertissement sur un `Future` jamais attendu.** Lève l'ambiguïté de précédence et fait passer le lecteur TypeScript de « rien ne tourne » à « je comprends ». (C18)
10. **Littéral typé par l'autre opérande, et bornes `in`.** Supprime la différence entre `s + 100` et `u + 255` selon le signe ; rend les fenêtres d'entiers lisibles sans les confondre avec un générique. (C12, C13)

---

## Les trois points où les autres experts se tromperont

1. **Ils défendront `|` et le ternaire au nom de la familiarité.** `string | null`
   et `c ? a : b` sont reconnus d'un coup par les lecteurs TypeScript et C.
   Le coût n'apparaît qu'après : `|` a quatre sens dans le même chapitre, et
   `?` en a trois. La familiarité d'un symbole ne compense pas qu'il désigne
   quatre choses.

2. **Ils traiteront `mut` et `own` au site d'appel comme de la cérémonie à
   supprimer.** Le style Go et Rust-inféré dira « le compilateur sait déjà ».
   Il ne le sait pas pour le lecteur : c'est précisément ce que le marqueur
   dit à qui lit l'appel, et c'est ce que le compilateur exige (E0283, E0798).
   Retirer le marqueur gagne un mot à l'écriture et perd la lecture.

3. **Ils proposeront une copie implicite de struct, ou une `async fn` qui
   démarre à l'appel comme en JavaScript.** Les deux raccourcis rouvrent des
   classes d'erreurs que le langage a déjà fermées : la copie silencieuse
   d'un tableau (E0794, règle consignée contre le changement de sens selon le
   contenu) et l'exécution d'une tâche sans consommateur (E0767, annulation,
   carrier). La réponse est de rendre la règle visible à l'écriture (`copy`,
   avertissement), pas de la remplacer par la règle du voisin.
