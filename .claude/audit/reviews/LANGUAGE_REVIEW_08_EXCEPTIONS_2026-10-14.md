# 08 — Les exceptions : du runtime à l'API

Revue du modèle d'erreur d'Axle — ce qu'il fait, ce qu'il coûte, et ce qu'un
développeur en pense après l'avoir écrit. **Tout ce qui est marqué « mesuré » a
été exécuté** ; le reste est lu dans les couches (runtime → codegen → sema →
surface).

---

## 1. Verdict, en une page

**Le cœur du design est bon, et meilleur que celui des deux langages dont il
s'inspire.** Trois choses le prouvent :

1. **`!` dans le type de retour est le bon endroit.** `: Config ! IOException`
   se lit comme une somme, exactement comme `: Config | null` se lit comme une
   option. Java met le même fait dans une clause `throws` *à côté* du type ; Axle
   le met **dans** le type, ce qui fait qu'un appel ne peut pas être lu sans le
   voir. C'est un gain réel sur Java, et c'est plus lisible que `Result<Config,
   IOException>` parce que le chemin heureux n'est pas enveloppé.
2. **`catch` en position d'expression est la meilleure pièce.** Rust oblige à
   descendre dans un `match` pour lire une erreur ; ici le chemin de secours
   s'écrit *là où la valeur est consommée*, en une ligne. Personne d'autre ne
   l'a.
3. **La couverture est polymorphique et alignée sur le dispatch** (par `TypeId`,
   côté sema comme côté codegen, avec un échantillon qui tient la couture
   stdlib). `catch e : Exception` attrape tout, `catch e : IOException` attrape
   `FileNotFoundException`, et **déclarer un parent couvre tous ses descendants**
   — y compris dans le `!` d'une signature.

**Et quatre choses coûtent cher, dans l'ordre où elles mordent :**

| # | Le problème | Gravité |
|---|---|---|
| 1 | **Aucun chaînage** : wrapper une erreur **perd l'originale** (« carry its message in the new one ») | 🔴 le plus coûteux en pratique |
| 2 | **Aucune conversion à la propagation** : le `!` d'une erreur « s'infecte » vers le haut, et la seule sortie est un `try`/`catch` manuel | 🔴 |
| 3 | **La taxe sur les opérations courantes** : `substring` et `removeAt` sont des erreurs **vérifiées** | 🟠 |
| 4 | **Trois comportements pour « hors bornes »** selon le récepteur | 🟡 |

**Le paradoxe à nommer**, parce que c'est lui qui décide de tout : la
non-silence est **totale**, donc *chaque* signature traversée par une erreur doit
la lister. La soupape existe — `! Exception` — et elle **fonctionne** (mesuré),
mais elle coûte précisément l'information que le modèle existe pour préserver.
Le langage pousse donc vers l'élargissement au moment où il faudrait resserrer.
Ce n'est pas un bug, c'est la **tension structurelle** du choix, et elle se
soigne par le chaînage (proposition P1), pas par un assouplissement.

*(Résolu depuis la rédaction : le `?` postfixe de propagation a été **retiré** —
il ne faisait rien, et le `!` de la signature est le seul contrat. Voir la note
« Les opérateurs » en [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#les-opérateurs).)*

---

## 2. Le mécanisme, du bas vers le haut

### 2.1 Deux transports, pas de l'unwinding

Ce n'est pas de l'unwinding — pas de `landingpad`, pas de SEH MSVC,
**toute fonction est `nounwind`**. Mais ce n'est plus un polling uniforme non
plus : le transport d'une faute se décide **par signature**, et une fonction en
porte un seul des deux.

- **Dans la valeur** — une fonction qu'un programme compile et qu'un appel
  direct atteint reçoit un **enregistrement de faute** (`ptr`, possédé par
  l'appelant) et rend `{ i64 tag, T }` (le tag seul quand elle ne rend rien).
  Elle écrit `(payload, class_id)` dans l'enregistrement et rend un tag non nul ;
  son site branche sur ce tag et lit l'enregistrement. **Le slot runtime n'est
  pas touché sur ce chemin.**
- **Dans le slot runtime** — tout le reste : une déclaration étrangère, un corps
  exporté, le point d'entrée, une machine de coroutine, un constructeur, une
  fonction atteinte par une valeur. Leurs sites sondent `axle_has_exception`
  comme avant.

Deux conséquences, toutes deux structurelles :

- **Le payload ne vit jamais dans une frame qui meurt** : il est matérialisé
  dans le stockage de l'appelant, donc pas de pointeur vers une frame rendue,
  pas de question de propriété à la frontière, et **pas d'allocation sur le
  chemin jetant** sauf si le programme boxe lui-même le payload.
- **L'appelant branche sur une valeur qu'il a déjà**, donc une fois la fonction
  inlinée le tag est la constante `0` sur tout chemin qui ne jette pas, et la
  branche de faute quitte le chemin chaud par propagation de constante
  ordinaire. C'est le point : non pas un garde moins cher, mais un garde qui
  cesse d'exister.

Une faute passe d'un transport à l'autre à exactement deux endroits
(`exceptions/unwind.rs`, `post_call_check.rs`) : une frame **non taggée**
ré-arme le slot avec ce qu'elle a lu d'un enregistrement, et une frame **taggée**
qui rencontre une faute levée par le slot (un constructeur, un `await`, un throw
natif) la sort du slot dans son propre enregistrement. `FailureSource` dit lequel
des deux un site lit.

**Conséquence pratique** : un `try` n'a pas de coût d'entrée, et une fonction qui
ne jette pas — la quasi-totalité du chemin chaud — ne paie **rien**. C'est bien
meilleur que Java (tables d'exceptions) et comparable à Rust sur le chemin
heureux.

> Le codegen **mutualise** l'épilogue de déroulement : deux sites qui rejouent la
> même liste de nettoyages partagent un bloc (`guard_split_reusing`), donc une
> frame qui possède une ressource et fait N appels jetants écrit la libération
> **une fois**.

### 2.2 Le dispatch et l'enregistrement

`try { … } catch e : X { … }` s'abaisse en **une chaîne de `i32 ==`** sur le
`class_id`, chacune comparée à `catch_closure(expected)` — l'ensemble {classe
attendue + tous ses descendants transitifs}, mis en cache sur le `HirProgram` et
lu en O(1). Une clause multi-type (`catch e : X | Y`) **unit** les fermetures.
Un `try` dont les clauses couvrent tout ce qui peut l'atteindre n'a **pas** de
queue de rethrow.

Au prologue de `main`, codegen pose un tableau `.rodata` de `(nom, class_id)` et
l'enregistre en **un** appel (`axle_register_exception_classes`) — seulement pour
un programme que sema a marqué `uses_exceptions`.

L'exception qui remonte jusqu'à `main` finit en `axle_unhandled_exception` :
affiche la classe et son message, libère l'arène, `exit(1)`.

### 2.3 La mémoire de l'objet jeté

L'objet est `malloc`'é **au site du `throw`**. Qui le possède dépend du chemin :

| Chemin | Propriétaire |
|---|---|
| throw local, `catch` qui lie | le **binding du catch** (propriétaire unique) |
| sortie du handler — chute, `return`, `break`, `throw` | `axle_exception_free(e)` sur **chaque** sortie qui abandonne le binding |
| `throw e` (rethrow) | re-stashé, jamais libéré (le binding « s'échappe ») |
| le binding est **stocké** ailleurs (champ, closure, `spawn`) | **fuite délibérée** — une fuite, jamais un alias pendouillant |
| jeté par un module stdlib | le runtime, via `emit_native_throw_and_unwind`, sur le verdict `value_owned` |

Le choix « fuir plutôt que libérer ce qu'un autre propriétaire tient encore » est
le bon, et il est écrit.

### 2.4 La couture avec la stdlib : **deux représentations pour une exception**

C'est le détail le moins connu et il mérite d'être dit : un `throw` dont la
classe est une **exception stdlib** ne prend pas le chemin du `class_id`. Il passe
par `axle_native_throw(nom, message)`, parce que le `TypeId` d'une exception
stdlib **diffère entre le module bitcode du stdlib (où le throw est émis) et le
programme utilisateur (où le `catch` matche)**. Le runtime canonicalise par
**nom** → id, via le registre peuplé au prologue de `main`.

Corollaire : le `catch` en aval lie un **placeholder par thread**, pas l'objet
que le site de `throw` a construit. Ce qui est perdu aujourd'hui : rien — les
classes d'exception du stdlib portent **zéro champ** (`Exception` n'a que
`message`, et le message, lui, passe). Ce qui serait perdu demain : le jour où une
exception stdlib porte un champ, ce chemin ne saura pas le transporter. À
connaître avant d'en ajouter un.

### 2.5 La frontière C et la concurrence

- **`extern "C"`** : « A panic must never unwind across the C-ABI boundary. » Un
  échec non récupérable atteint une entrée C s'écrit `abort_with_diag` (message
  sur stderr puis `abort`) — jamais un `panic!`.
- **Les fautes implicites** (division par zéro, `a[i]` hors bornes) passent par
  `axle_panic_oob` / `axle_panic_msg` : affichage + `exit(1)`, **sans
  déroulement**. Mesuré :

  ```
  $ ./x3out
  axle: index 7 out of bounds for length 3
  rc=1
  ```

  avec un `catch e : Exception { return 99; }` autour — **il n'intercepte rien**.
- **Concurrence** : le `!` d'un callee **voyage avec le handle** `Future<T>` et
  est chargé **au verbe qui le draine** (`await`, `.timeout`, `await all`), pas
  au lancement. Le runtime porte le raise d'un contexte à l'autre
  (`exception/stash.rs`, `StashedException` : machine→awaiter, tâche→porteur,
  ouvrier→joineur). `Thread::run` fait exception : chargé au lancement.
- **Trou résiduel documenté** : un handle reçu, stocké sur le tas par le callee,
  puis consommé par une **troisième** fonction après le retour de l'appelant —
  aucun binding ne le trace. C'est écrit dans `exception_check.rs`, et c'est le
  seul endroit où la comptabilité se perd.

---

## 3. La surface, et ce que chaque pièce vaut

### 3.1 Déclarer

```axle
exception NotFound {
    code : i32;
    path : string;
    constructor(message : string, code : i32, path : string) {
        super(message);          // message vit sur Exception, la racine
        self.code = code;
        self.path = path;
    }
}
```

`exception` est un mot-clé **dédié** — une `class` ne peut pas hériter
d'`Exception` (E0001, avec un pointeur vers la bonne forme), et une exception ne
prend ni paramètre de type, ni trait, ni `@derive`. **C'est une force, pas une
redondance** : le mot garantit qu'une chose jetable n'est pas une classe
ordinaire.

**Prix** : on perd ce qu'une classe a de plus — les traits, donc l'`@derive`, donc
un `toString` dérivé. Une exception est un objet à champs et à méthodes, rien de
plus.

### 3.2 Jeter

`throw NotFound(path)` — **construit et jette en un pas**, sans `new` ; `throw
new X()` est refusé (E0001). Concision réelle, magie positionnelle assumée : la
même expression est une construction dans un `let` et un abandon dans un
`throw`.

`throw e` **relance** une valeur existante.

### 3.3 L'ensemble d'erreurs `!`

```axle
fn load(p : string) : Config ! IOException, ParseException { … }
```

L'ensemble est **requis** : un corps qui jette, ou qui appelle quelque chose qui
jette, doit le lister ou l'attraper. Mesuré, les messages (E0005) nomment le
site, le callee, la classe et la règle. **Excellents.**

### 3.4 La propagation — implicite, sans marqueur

L'obligation est portée par la **signature**, pas par le site : `exception_check`
exige que l'erreur soit couverte par un `catch` ou listée dans le `!` courant.
Un appel dont le callee déclare `! X` propage **de lui-même** — il n'y a **pas**
de marqueur au site, et le `?` postfixe a été retiré précisément parce qu'il ne
faisait rien.

C'est la force du modèle (l'erreur est dans le type, donc le site n'a rien à
dire) **et** sa faiblesse : un corps de dix lignes ne dit pas *lesquelles* de ses
lignes peuvent échouer. Le jour où `cause` existe, un marqueur au site
redeviendrait utile — mais c'est `!` qu'il porterait, pas `?` (voir la
[`07`](LANGUAGE_REVIEW_07_LECTURE_CROISEE_2026-10-14.md) et [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#les-opérateurs)).

### 3.5 Attraper — la pièce maîtresse

```axle
// bloc
try { return divide(a, b); } catch e : ArithmeticException { return 0; }

// expression — la partie que personne d'autre n'a
let raw : string = readFile(p) catch e {
    log("read failed: " + e.message);
    return defaultConfig();          // …ou quitte
};
return parseConfig(raw) catch _ { defaultConfig(); };   // …ou fournit une valeur
```

Le handler doit **produire une valeur** (sa dernière instruction, avec son `;`)
**ou sortir**. Mesuré, le refus est propre :

```
E0001: the `catch` handler neither produces a value nor exits
Help: End the handler block with an expression of the guarded type (its value
      replaces the failed call), or exit with `return` / `throw`.
```

**Multi-catch** : `catch e : A | B` — `e` est typé **la base commune la plus
proche**, donc pour discriminer il faut un `is` :

```axle
catch e : A | B {
    if (e is A) { return 1; }        // mesuré : ✓, le narrowing marche
    return 2;
}
```

### 3.6 Le constructeur qui jette

`constructor(...) ! E`, et `new X(...)` propage `E` comme n'importe quel appel.
Un `new` qui échoue démonte l'objet **à moitié construit** et les possédants de
la frame, **exactement une fois**. Mesuré : `let c : C = new C(v);` dans une
fonction qui déclare `! Bad` compile et propage.

C'est mieux que Java (objet partiel observable) et plus lisible que Kotlin. *(La
surcharge de constructeur est livrée depuis : plusieurs `constructor`s choisis
par arité puis par type.)*

### 3.7 Le `finally`

Sémantique **spécifiée et échantillonnée**, ce qui est rare :

- un `return` dans le `try` calcule sa valeur **avant** que le `finally` tourne ;
- les `finally` imbriqués sortent en **LIFO** ;
- un `finally` qui ne jette pas **préserve l'exception en vol** (message compris) ;
- un `throw` dans le `finally` est **hors de la région protégée** — E0005 s'il
  n'est pas couvert plus haut ;
- `defer` (par bloc) et `finally` (par construction) s'ordonnent : les `defer`
  d'abord.

### 3.8 Abandonner

`std::ffi::runtime::panicMsg(msg)` — un `extern "C" fn` `: void`, dans un module
`ffi/`. Et **`panicMsg` ne peut pas tenir une position de valeur** : Axle n'a pas
de type `Never`, donc il ne peut pas remplir un `catch _ { … }` ni un bras de
`match`.

---

## 4. Comparé à Rust, Java et TS

| | Rust | Java | TypeScript | **Axle** |
|---|---|---|---|---|
| Où vit la faiblesse | type de retour `Result<T,E>` | clause `throws` | nulle part (`throw` non typé) | **type de retour `T ! E`** |
| Le chemin heureux est-il enveloppé | oui (`Ok`) | non | — | **non** |
| Vérifié par défaut | oui | seulement `Exception` | non | **oui, toutes familles** |
| Le site de propagation est marqué | `?` obligatoire | non | non | **aucun marqueur (implicite)** |
| Conversion à la propagation | `?` + `From` | non | non | **aucune** |
| Chaînage | `source()` | `getCause()` | `cause` | **aucun** |
| Chemin de secours en expression | `match`/`unwrap_or` | non | `??`/`catch` (promesses) | **`catch` en expression** |
| Coût du chemin heureux | 0 | table d'exceptions | — | **branche sur un tag, élidée si prouvé non-jetant** |
| `unreachable` en valeur | `!` / `panic!` | — | `never` | **refusé** (`panicMsg : void`) |

Axle gagne sur quatre lignes et perd sur trois. **Les trois perdues sont les
mêmes que Java perd** — et ce sont exactement celles qui font qu'on n'écrit pas
d'erreurs typées en Java : pas de conversion, pas de chaînage, pas de `never`.

---

## 5. Les problèmes de DX

### 5.1 🔴 Aucun chaînage — le wrap **perd** la cause

```axle
catch e : IOException {
    throw ConfigParseException(0, "io error: " + e.message);
}
```

`e` est mort à la fin du handler, et il n'existe **aucun** chemin pour retrouver
l'originale : `Exception` n'a que `message`, la doc le dit (« Axle has no
exception chaining, so the original `IOException` **is not reachable** from the
wrapper — carry its message in the new one »). Vérifié : `cause` n'apparaît
nulle part dans la hiérarchie ni le runtime.

**Pourquoi c'est le n°1** : le wrap est le **deuxième** usage des erreurs après
la propagation, et c'est le seul moyen de resserrer un `!` (voir 5.2). On paie
donc le wrap à chaque frontière de module — et on jette l'information au moment
précis où on la remplace. Déboguer une pile de trois couches devient une
archéologie de messages concaténés.

**Ce qu'il faudrait** : un champ `cause : Exception | null` sur `Exception`, posé
par le constructeur (`super(message, cause)`), **et** une règle qui rende le wrap
sûr par défaut — par exemple, un diagnostic quand un `catch` construit une
exception **sans** passer `e` d'une façon ou d'une autre. Aujourd'hui, rien ne
distingue un wrap qui transporte le contexte d'un wrap qui le détruit.

> C'est la proposition **P1**, et c'est la correction à plus fort effet de toute
> la revue. *(Un chantier est en cours sur cette branche pour l'ajouter.)*

### 5.2 🔴 Aucune conversion : le `!` s'infecte

En Rust, `?` convertit via `From` : une `io::Error` devient l'erreur de
l'appelant sans code. En Axle il n'y a **rien** — la propagation est un test
d'**appartenance à l'ensemble** :

```axle
fn read(p : string) : string ! Io { … }
fn f(p : string) : string ! App { return read(p); }
```

```
E0005: call to `read` may raise `Io`, which is neither caught nor declared in
       this function's `!` error set
```

Mesuré. Donc pour passer d'un `! Io` à un `! App` il faut **un `try`/`catch`
explicite par frontière**. La forme la plus courte qui existe est d'une ligne —
et c'est déjà bien :

```axle
fn short(p : string) : string ! App {
    return read(p) catch e { throw App(1, "io: " + e.message); };
}
```

…mais elle ne convertit rien : elle **remplace**, et perd la cause (5.1). Les
deux trous se cumulent : *convertir* et *conserver* sont deux choses qu'Axle
demande d'écrire à la main, l'une après l'autre.

**Conséquence de bord, et c'est la vraie tension** : comme il n'y a pas de
conversion, la seule façon de ne pas énumérer les erreurs jusqu'en haut est
d'**élargir** la signature. Et la soupape marche : `! Exception` (mesuré) et
`! RuntimeException` (mesuré — couvre les neuf classes de la famille d'un seul
nom). Mais `! Exception` **détruit exactement l'information que le modèle
existe pour porter**. Le langage récompense donc l'écriture de la mauvaise
signature.

Ce que ça vaut quand même : le `catch` en aval **garde** le type
(`catch e : Io` marche sur une fonction déclarée `! Exception` — mesuré). La
perte est dans la signature, pas dans le dispatch.

### 5.3 🟠 La taxe : `substring` est une erreur vérifiée

Mesuré :

```axle
fn f(s : string) : i32 { return s.substring(0, 1).length; }
```
```
E0005: call to `substring` may raise `IndexOutOfBoundsException`, which is
       neither caught nor declared in this function's `!` error set
```

Découper une chaîne demande donc un `! IndexOutOfBoundsException` ou un `try`.
Idem `ArrayList.removeAt`, `argAt`, `absChecked`, et **tout** ce qui déclare
`IndexOutOfBoundsException`.

Ce n'est pas un accident : c'est un **choix argumenté** — le stdlib est tenu à la
même règle que le code utilisateur, sans drapeau (`exception-and-return.md` :
*« a standard library exempted from the rule hides what it raises where nobody
looks »*), et le prix est payé à l'intérieur du stdlib lui-même, où
`net/http.axle` « handle the IndexOutOfBoundsException their `substring` cuts can
raise rather than letting it out of a `: i32` signature ».

**Mais le prix est payé par l'utilisateur, sur chaque découpe.** Trois sorties,
par ordre de préférence :

1. **Ne pas jeter, là où l'absence est représentable.** Un `substring` hors
   bornes a une réponse évidente (`null`, ou un clamp) — comme `get` face à
   `removeAt`. La cohérence actuelle est bancale : *pourquoi* `get` renvoie-t-il
   `T | null` et `substring` jette-t-il ? La doc justifie l'asymétrie
   « lecture / écriture », mais `substring` est une lecture.
2. **Rendre la famille « bug » non vérifiée** (c'est la proposition de la revue
   croisée) — c'est-à-dire assumer la distinction Java : `IndexOutOfBounds`,
   `Arithmetic`, `NullPointer`, `ClassCast` ne demandent pas de déclaration.
   Rompt « aucune exemption », donc c'est une décision écrite, pas un ajustement.
3. **Ne rien changer, mais l'annoncer** : la soupape `! RuntimeException` marche
   (mesurée) et **n'est documentée nulle part** dans les pages publiques. Une
   seule phrase dans le tour ferait tomber la taxe à un mot par fonction.

### 5.4 🟠 Trois comportements pour « hors bornes »

| Ce qu'on écrit | Ce qui se passe | Vérifié |
|---|---|---|
| `xs.get(7)` sur une `ArrayList` | renvoie `null` | ✓ (`i32?` — c'est le message du compilateur) |
| `xs.removeAt(7)` | **jette** `IndexOutOfBoundsException`, vérifiée | ✓ |
| `a[7]` sur un tableau | **tue le processus** (`axle: index 7 out of bounds for length 3`, rc=1) — **inattrapable** | ✓ mesuré, avec un `catch e : Exception` autour qui n'intercepte rien |

Trois opérations voisines, trois modes d'échec opposés : l'un renvoie une
absence, l'autre une exception, le troisième la mort. Le langage argumente
chacun séparément (et le troisième est défendable : une faute d'index est un bug),
mais **rien ne les présente ensemble**, donc rien n'apprend au développeur lequel
il vient d'écrire. C'est le seul endroit du modèle où une même idée se paie de
trois façons.

### 5.5 🟡 Pas de `Never` — `panicMsg` ne vaut rien en position de valeur

`panicMsg` est `: void`, donc :

```axle
// impossible aujourd'hui
let v : i32 = ok() catch e { panicMsg("can't happen"); };   // le handler ne fournit rien
```

Il faut écrire `catch e { … return 0; }` ou sortir autrement. Corollaire : un
`match` qui devrait avoir un bras « impossible » doit fabriquer une valeur
bidon. Un type `Never` (ou `!` en position de type, comme Rust) corrige les deux
et **débloque l'usage de `throw` comme bras de `match`**.

### 5.6 🟡 Une clause `catch` masquée n'est signalée par personne

La doc publique l'écrit elle-même : mettre `catch e : IOException` **avant**
`catch e : FileNotFoundException` « the compiler accepts it but it's **useless
code** ». Un `catch` inatteignable est du code mort, et l'analyse existe déjà
(la couverture est polymorphique et par `TypeId`) — la détection est à quelques
lignes. Mais la famille de warnings est **déclarée et jamais émise** ([`§75`]).
À faire avec elle.

---

## 6. Ce que j'ai mesuré (et qui contredit parfois ce qui circule)

| Sonde | Résultat | Ce que ça établit |
|---|---|---|
| `throw` d'une `RuntimeException` hors `!` | `E0005` | **la famille « unchecked » est vérifiée** — `stdlib/lang.md` (« Sema does **not** require… ») était faux, la spec et la page publique ont raison |
| `throw` d'une exception utilisateur hors `!` | `E0005` | idem, sans exception |
| `ArrayList.removeAt` sans `!` | `E0005` | la taxe est réelle, sur une opération banale |
| `s.substring(0,1)` sans `!` | `E0005` | **une découpe de chaîne est une erreur vérifiée** |
| `! RuntimeException` sur un corps qui appelle `removeAt` | `✓` | **la soupape famille marche** — un mot couvre les neuf classes. Non documentée |
| `fn f() : i32 ! Exception { throw Io("io"); }` + `catch e : Io` | `✓` | élargir la signature ne perd pas le type **au catch** |
| `return read(p) catch e { throw App(1, "io: " + e.message); };` | `✓` | **le wrap d'une ligne existe** (et perd la cause) |
| `catch e : A \| B` puis `if (e is A)` | `✓` | le narrowing dans un handler marche |
| `new C(v)` sur un constructeur `! Bad` | `✓` | le contrat d'erreur du constructeur fonctionne |
| handler qui ne fait que `eprintln` | `E0001` + un `Help` exact | « logger et continuer » n'a **pas** de forme en expression |
| `a[7]` hors bornes sous `catch e : Exception` | `axle: index 7 out of bounds…`, rc=1 | **la faute implicite tue le processus, inattrapable** |
| `cause` dans la hiérarchie / le runtime | introuvable | **aucun chaînage**, confirmé |
| `class A : Wrap<i32>` + l'implémentation **correcte** | `E0029: method `w` … does not match the signature declared by trait `Wrap`` | **un trait générique n'est pas implémentable** ([`§116`]) — donc le `From<T>` de Rust est *inexprimable*, pas seulement absent |

---

## 7. Ce que je changerais, dans l'ordre

| # | Proposition | Coût | Ce que ça débloque |
|---|---|---|---|
| **P1** | **`Exception.cause`** + un `super(message, cause)`, **et** un diagnostic quand un `catch` construit une exception sans y passer `e` | un champ + une règle de sema | le wrap cesse de détruire l'information. **C'est la correction à plus fort effet de toute la revue** |
| **P2** | **Documenter les deux soupapes** : `! RuntimeException` couvre la famille des bugs ; `! Exception` à une frontière de requête | une page | la taxe du 5.3 tombe à un mot, sans changer une ligne de compilateur |
| **P3** | Décider du sort de `substring` (nullable plutôt que jetant) — ou assumer et l'écrire | décision de surface | cohérence avec `get`, et la découpe cesse d'être un cas d'erreur |
| **P4** | **Un type `Never`** (ou `!` en position de type) | un type + la coercition | `panicMsg` en position de valeur, `throw` en bras de `match`, plus de valeur bidon pour un cas impossible |
| **P5** | **Conversion à la propagation** (`?` + quelque chose comme `From`) — **après** la détection d'ambiguïté de surcharge ([`§5.12`]) | chantier | un `!` se resserre sans `try`/`catch` par frontière |
| **P6** | Un warning sur une clause `catch` masquée | avec la famille de warnings ([`§75`]) | du code mort cesse de passer pour un filet |

P1 et P2 sont indépendants de tout le reste et se livrent seuls. P3, P4, et P5
sont des **ruptures** ou des chantiers : ils appartiennent au lot, avec la
politique de migration.

---

## 8. Le mot final

Le modèle est **meilleur que celui de Rust pour lire, et meilleur que celui de
Java pour écrire** — `!` dans le type de retour et `catch` en expression sont
deux vraies bonnes idées, et le chemin heureux ne paie rien. Ce n'est pas un
compromis entre les deux : c'est un troisième point, et il tient.

Ce qui manque n'est pas dans le modèle, c'est dans **les deux gestes qui font
vivre un modèle d'erreurs au quotidien** : *convertir* et *conserver*. Axle
demande d'écrire les deux à la main, à chaque frontière, et l'un des deux
détruit irrémédiablement ce que l'autre vient de recevoir. C'est le seul endroit
où le langage est franchement moins bon que Rust — et c'est réparable en un
champ, une règle et un paragraphe de doc. Le reste (la taxe de `substring`, les
trois modes d'échec) se discute ; ça ne se **répare** pas de la même façon, parce
que ce sont des choix.

*(Le `?` postfixe, qui occupait la moitié de cette section dans la version
d'origine, a été retiré du langage : un marqueur qui ne marquait rien et coûtait
des parenthèses. Le site d'appel n'a plus à rien dire — c'est la force et la
faiblesse du modèle, et elle est désormais assumée telle quelle.)*
