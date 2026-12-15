# Axle : vision de syntaxe, lentille SYSTÈME, PERFORMANCE et INTEROP

Expert 10 sur 10. Périmètre : boucles et itération, SIMD, `unsafe`, FFI et `extern`,
callbacks, layout, tableaux, bornes, arithmétique, annotations, allocation.
Le dépôt n'a pas été modifié. Ce document et `scratch.axle` sont les seuls fichiers écrits.

Convention de lecture : ce qui est écrit `[Axle actuel]` a été vu dans un fichier cité.
Ce qui est écrit `[Proposition]` est une décision de cet expert, avec son coût.

---

## 0. Méthode, et deux écarts de vocabulaire à connaître

**Lu.** Pages `docs/public/` de la langue (`language/tour.md`, `conventions.md`,
`generics-and-traits.md`, `pattern-matching.md`, `enums.md`, `concept-index.md`),
`vectorisation/simd.md`, `vectorisation/annotations.md`, `interop/ffi.md`,
`interop/exporting.md`, `memory/memory.md`, `memory/structs-copy-and-own.md`,
`concurrency/tasks-and-async.md`, `optimisations/arithmetic.md`,
`optimisations/bounds-checks.md`, `toolchain/manifest.md`, `getting-started/hello.md`.
Pages `docs/internal/` : `language.md`, `north-star.md`, `frontend/README.md`,
`errors/README.md`, `memory/README.md`, `simd/README.md`, `simd/vec-types.md`.
Samples : une vingtaine de `tests/samples/compile_pass/` (simd, ffi, unsafe, operators,
enums, structs, loops, classes, integers, concurrency, arrays), 7 de
`pending_features/`, 3 de `compile_fail/`, `examples/mario/src/…`, et les modules
`crates/5-stdlib/axle_stdlib/axle/{collections/arraylist, core/checks, numeric/math,
concurrent/concurrent, io/io, text/json, ffi/libm}.axle`.

**Écart 1 : le nom du type vectoriel.** La consigne parle de `Vec<T,N>`. La surface
publique est `f32x8`, `i32x4`, etc. (`simd.md`, l. 95-112). `Vec<elem, lanes>` n'existe que
dans les pages internes (`simd/README.md` l. 3, `simd/vec-types.md` l. 1-3). Deux noms pour
une même chose, dont un seul est écrit par l'utilisateur.

**Écart 2 : la syntaxe `let mut`.** `simd.md` l. 595 écrit `let mut i : i32 = 0;`. Ce
n'est pas une forme d'Axle : la langue dit `var` (`tour.md` l. 316-324), et les samples
`compile_pass/simd/autovec_counted_while_agrees.axle` écrivent `var i : i32 = 0;`. Le
document de référence contredit le compilateur et les tests.

---

## 1. Audit de l'existant

### 1.1 Ce qui est bon, et qu'il faut garder

- **Les fenêtres d'entiers bornés** (`i32<0..28>`, `tour.md` l. 242-301). C'est la
  meilleure idée de la langue pour ma lentille : une borne est une preuve que le
  compilateur tient, pas une vérification à l'exécution, et `E0820` refuse la
  preuve manquante à la compilation. Le même mécanisme peut porter les diviseurs et les
  indices (section 2).
- **`T.from` / `T.clamp` / `T.exact`** (`tour.md` l. 761-783). Trois politiques
  nommées pour une conversion qui peut perdre une valeur. C'est exactement la
  bonne granularité, et elle n'est pas assez utilisée.
- **`for (i of 0..n)`**, borne haute exclusive, `0..=n` inclusive. Une seule forme
  de compteur, lisible, et `for (v of xs)` pour les éléments.
- **Le passage nommé `mut x` / `own x` à l'appel** (`tour.md` l. 1239-1247).
  L'appelant écrit le droit que la signature réclame. Pour la performance, c'est
  une information utile qui reste visible à la lecture.
- **`unsafe { }` comme couture repérable par `grep`** (`ffi.md` l. 149-178).
- **`extern "C" fn` sans corps = import, avec corps = export** (`exporting.md` l. 19-34).
  La présence du corps décide, il n'y a pas deux mots pour une même chose.
- **`@vectorize` et `@unroll` placés au-dessus de la boucle**, et la boucle qui garde
  ses parenthèses `for (i of 0..n)`.

### 1.2 Incohérences, redondances, coûts

Chaque point est numéroté (A1 à A18) pour être repris dans la table de cohérence et
la liste des changements.

**A1. Le cast `as` a trois sens selon la source, et une doc qui se contredit.**
`x as i32` sur un flottant tronque vers zéro et sature (`tour.md` l. 737-738).
La même page dit que `x as T` « wraps, truncates or saturates, and says nothing »
(l. 778). Pour les entiers, le même `as` enveloppe. Pour les flottants en entier, on a en
plus `truncToInt()`, `floorToInt()`, `ceilToInt()`, `round()` (l. 739-742). Le sample
`compile_pass/ffi/link_name_sqrt.axle` l. 16-18 affirme au contraire que « `as` is
rejected » pour ce cas, et utilise `r.truncToInt()`. Ce commentaire contredit `tour.md`.
Au total, quatre spellings pour une conversion flottant vers entier.

**A2. Trois ou quatre façons d'accéder à la mémoire sans vérification.**
`p[i]` sur `ptr<T>` (`ffi.md` l. 180-213, sans borne), `*p` (l. 149-178),
`getUnchecked(arr, i)` (l. 215-250), `getU32BEUnchecked` (l. 282). Trois codes d'erreur
distincts pour une seule idée, « opération hors contrat unsafe » : `E0707` pour les
pointeurs, `E0708` pour les accès non vérifiés, `E0763` pour les mots. Le lecteur doit
apprendre trois codes pour une seule règle.

**A3. Le gate `unsafe` ne traverse pas un appel.** `ffi.md` l. 212 : « The gate does not
cross a call, so a function that indexes a pointer parameter needs its own `unsafe`
block ». Résultat, dans `compile_pass/unsafe/ptr_index_write_through_param.axle`, la
fonction `fill(buf : ptr<i8>, n : i64)` ouvre son propre bloc `unsafe`, et son
appelant en ouvre un autre. Le contrat n'est pas dans la signature : il est répété
à chaque bloc, et la fonction `fill` ne dit pas qu'elle exige l'unsafe.

**A4. Des fonctions libres qui agissent sur une valeur.** `getUnchecked(arr, i)`,
`setUnchecked(arr, i, v)` (`ffi.md` l. 215-245), `getU32BE(buf, 0)`,
`setU32BE(buf, 8, magic)` (l. 252-284). Le sujet, c'est le tableau ou le buffer, et il
est passé en premier argument. La règle maison (`CLAUDE.md` section 6, CONV-041) dit
justement : « behaviour has a receiver ». La surface publique viole la règle que la
base de code s'impose. La même page, `tour.md` l. 1702-1703, écrit `text::f64ToString(x)` et `x.sqrt()`,
donc la langue a déjà les deux, sans critère net pour choisir.

**A5. Arithmétique de pointeur à la main.** `(base + i * 8) as ptr<f64>` (`ffi.md`
l. 164, l. 510, et `examples`) : on convertit en `i64`, on multiplie par une taille
écrite à la main, on reconvertit. `(*a).x` (`exporting.md` l. 52) : l'accès à un champ
d'un pointeur de struct passe par une déréférence entre parenthèses, alors que
`a.x` sur un objet est la forme courante. Le pointeur n'a pas d'arithmétique propre
(`p + n` en éléments), donc chaque programme FFI réinvente la taille et l'erreur de
taille est silencieuse.

**A6. L'opérateur d'adresse `&` est utilisé mais absent de la table des opérateurs.**
`ffi.md` l. 391 écrit `qsort((&xs[0]) as ptr, …)`, et `compile_pass/ffi/c_function_pointer_callback.axle`
fait de même. La table des opérateurs de `tour.md` (l. 664-680) ne le mentionne pas,
ni `concept-index.md`. Un opérateur qui sert à l'FFI n'est pas listé avec les autres.

**A7. `extern` a quatre rôles, et `@link` renomme une quatrième chose.** `ffi.md`
l. 12-22 : `extern "C" fn` (import ou export selon le corps), `extern "C" struct` (layout
venu de l'autre côté), `extern "C" (A, B) => R` (pointeur de fonction fin), `extern "C"
from "lib" { }` (groupe d'imports et bibliothèque). Le même mot décrit l'ABI d'un appel,
celle d'un enregistrement et celle d'un pointeur. Le renommage passe par une annotation
`@link(symbol = "write")` (l. 91-101), qui n'a pas la même grammaire que les autres.

**A8. Trois conventions pour une clé-valeur dans les annotations.** `@vectorize(width: 8)`
(`annotations.md` l. 80), `@link(symbol = "write")` (l. 143), `@target(os = linux)`
(l. 323). Les appels nommés (`tour.md` l. 1329, `checker(size: 128, …)`) et les littéraux
de struct (`Point { x: 1 }`) utilisent `:`. Les défauts de champs utilisent `=`
(`tour.md` l. 997-999). Trois usages de `:` et `=` pour la même idée « ce nom reçoit
cette valeur ».

**A9. Deux familles d'annotations sous une seule syntaxe.** Les annotations de boucle
forment un ensemble fermé de quatre graphies (`annotations.md` l. 349-351). Les
annotations de déclaration sont une autre liste, avec des « axes » en mots nus
(`@float(fast)`, `@heat(cold)`, `@inline(always)`, l. 158-165). `@wait(…)` existe mais
seule la stdlib peut l'écrire (l. 124-126) : un mot de la grammaire que l'utilisateur
ne peut pas employer, et qui se rejette en `E0011` comme une faute de frappe.

**A10. `@vectorize` demande, il ne garantit ni ne signale.** `annotations.md` l. 57-60 :
« Enables the loop vectoriser on this loop ». Et l. 361 : « A loop with a loop-carried
dependence stays scalar whatever it is annotated with ». Une boucle annotée qui reste
scalaire ne produit ni erreur ni avertissement. Le lecteur ne sait pas si son
annotation a été suivie.

**A11. La vectorisation automatique dépend de la forme syntaxique du texte.** La
réécriture de sema (`simd.md` l. 454-607) couvre des formes précises : une boucle
`while` n'est réécrite que si son compteur est déclaré juste au-dessus, si le test est
`i < n` ou `i <= n`, et si le dernier énoncé du corps est `i = i + 1` (l. 588-591).
Une boucle `while` qui fait `i += 1` ailleurs, ou un `if` sans `else` qui range, reste
scalaire sans que personne le dise. La liste « What the rewrite does NOT do » (l. 570-586)
est la seule trace de ce choix, et elle vit dans une page de documentation, pas dans le
compilateur. Le coût de performance dépend de l'ordre des mots, et rien ne l'annonce.

**A12. Un masque est un vecteur d'entiers.** `a.lt(b)` renvoie `iWxL` (`simd.md`
l. 194-196). `select(mask, a, b)` prend « the matching integer shape » (l. 178). Le
résultat d'une comparaison est donc un `i32x8` comme un autre, et un calcul arithmétique
sur un masque type-checke. L'exemple `f32x8.select(a.lt(b), a, b)` (l. 233-234) est
lisible, mais rien n'empêche de passer `a.lt(b) + b`.

**A13. Producteurs sur le type, opérations sur la valeur, dans un couple symétrique.**
`f32x8.load(buf, i)` se lit sur le type, `v.store(buf, i)` sur la valeur. Écrire
`f32x8.store(v, buf, i)` est rejeté en `E0714` (`simd.md` l. 210-213). La règle est
claire et écrite, mais la paire `load`/`store` est asymétrique : un lecteur doit mémoriser
le côté de chaque verbe.

**A14. Le débordement a quatre familles.** `+ - *` enveloppent « in every build »
(`tour.md` l. 643-646). Une constante qui déborde est une erreur de compilation
(l. 410-413, l. 645-646). Les méthodes d'intention sont `wrappingAdd`, `saturatingAdd`,
`checkedAdd` (l. 650-656), et `x as T` dit « says nothing » (l. 778). Il n'existe aucun
moyen d'écrire « dans cette fonction, un débordement sature », donc un noyau DSP doit
répéter `saturatingAdd` à chaque opération.

**A15. La division par zéro est une garde, pas une fait.** `arithmetic.md` décrit
l'élision de la garde de division quand le diviseur est « provably safe ». Mais la
langue ne permet pas d'écrire ce fait dans le type : `i32<1..>` n'est pas défini
(seules les fenêtres fermées `i32<0..28>` sont décrites, `tour.md` l. 248-263), et la
doc de l'arithmétique n'explique pas comment une fenêtre de type nourrit la garde.

**A16. Des littéraux qui répètent le type.** `buf[i] = 20 as i8;` et `buf[i] + (1 as i8)`
dans `compile_pass/unsafe/ptr_index_write_through_param.axle`. La langue dit pourtant :
« A literal takes the type of whatever it flows into » (`tour.md` l. 221-223). Le
cast est redondant, et il laisse croire que le littéral seul ne suffit pas.
Le type est aussi répété dans `let intBox : Box<i32> = new Box<i32>(42);`
(`generics-and-traits.md` l. 140-141) et `let a : Texture = new Texture(128);` (`tour.md` l. 103).
Le document interne dit que « a `let` may omit its type when the initialiser settles it »
(`language.md`, Philosophy), et pourtant chaque sample annote.

**A17. Une frontière floue entre prélude et chemin qualifié.** `println(...)` est
prélude, `Console::println(...)` est le même appel (`hello.md` l. 35-40). `sleep(ms)`
est prélude (`concurrency/tasks-and-async.md`), et `Async::sleep(1)` est la forme dans
une fonction `async` (`tour.md` l. 1616). `exit(101)` est appelé sans import dans
`compile_pass/operators/all_ops.axle`, alors que `tour.md` ne le documente que sous
`use std::sys::exit as quit;` (l. 1734). Le lecteur ne sait pas quoi est prélude.

**A18. Les nombres magiques dans les `match` de l'exemple phare.**
`examples/mario/src/platform/input.axle` écrit `75 => Action::Left`, `77 => Action::Right`,
`72 => Action::Jump`. La langue offre les constantes en motif (`tour.md`, pattern-matching
l. 195-215, « This is what lets you match against named constants instead of scattering
magic numbers »). L'exemple officiel ne s'en sert pas. Le motif enseigné n'est pas le motif
écrit.

**A19. La virgule-point-virgule et les points de séparation.** `tour.md` l. 88-89 dit
que les champs se séparent par `;` ou `,`, « which the parser also accepts ». La page `tour.md` l. 1070-1072
écrit `r : string,` dans un corps de classe, et l. 1074-1075 `r : string | null,`. Les deux
séparateurs sont acceptés, et le lecteur doit choisir sans règle.

**A20. Le point d'exclamation a quatre sens.** `: i32 ! IOException` (erreurs,
`tour.md` l. 1388-1392), `!condition` (négation, `core/checks.axle` `if (!condition)`),
`x !is f64` (test de type, `pending_features/codegen_incomplete/type_operations.axle`),
et la forme postfixe `expr!` réservée (`north-star.md` l. 79). Un seul caractère pour
quatre rôles, dont un réservé.

**A21. `E0001` est un fourre-tout.** Le même code couvre : un type de support non entier
(`enums.md` l. 57-59), un discriminant en double (l. 57-59), un or-pattern qui lie une
valeur (`pattern-matching.md` l. 280-281), une arité de `Iterator` (`generics-and-traits.md`
l. 616-617), deux annotations `@float` en désaccord (`annotations.md` l. 130-134 et
`compile_fail/float_axis_conflict.axle`), un décalage à compte négatif (`simd.md` l. 394),
un `@inline(always)` avec `@heat(cold)` (`annotations.md` l. 245-247). Un utilisateur qui
cherche « E0001 » ne retrouve pas une cause. C'est un coût pour l'éditeur (LSP) comme pour
la documentation.

**A22. Plusieurs façons de dire « implémente ».** Entête `class C : Tr`
(`tour.md` l. 117-133), bloc `impl Tr for T` (`generics-and-traits.md` l. 382-420),
méthode nommée `fn Tr::m` (l. 422-483), et conformité structurelle sans déclaration
(`generics-and-traits.md` l. 255-262, `E0606`). La quatrième voie fait qu'un type satisfait
une borne sans que rien ne le déclare. Pour l'interop, c'est un risque : une fonction C ne
répond pas à une conformité implicite.

**A23. Deux spellings de la concurrence pour un même besoin.** `await all [ … ]`
(`compile_pass/concurrency/await_all_basic.axle` l. 13) et `Async::all` (`concept-index.md`
l. 59 les donne tous deux). `Thread::run(f, args…)` et `Thread::create(f, args…)` puis
`t.run()` (`tour.md` l. 1648). Chaque fois, un second chemin pour une même opération.

**A24. Le layout a une syntaxe par cas.** `sizeof<MSG>()` prend un argument de type
entre chevrons (`ffi.md` l. 330), `offsetof(MSG, message)` prend le type comme premier
argument sans chevrons (l. 326). Deux écritures d'une même famille de constantes de layout.
Le layout se déclare par `extern "C" struct` (l. 299-305), puis se restreint par
`@layout(packed)` (l. 337-343), deux annotations sur une même idée.

**A25. Le pas de boucle n'existe pas.** `for (i of lo..hi)` n'a pas de pas. Un noyau
SIMD par blocs de huit écrit donc un `while` avec un compteur (`simd.md` l. 593-600),
ou une boucle d'indices décalés par `i * 8`. La boucle qui vectorise le mieux (`while`
ou `for`) est celle qui a le moins de sens à la lecture.

**A26. Le SIMD et la boucle scalaire ne partagent pas de forme.** Le noyau manuel
`dot` (`simd.md` l. 340-352) charge deux blocs de quatre, avec des indices littéraux
`load(a, 4)`. La boucle scalaire équivalente (`compile_pass/simd/autovec_axpy_vs_manual_simd_agree.axle`)
est un autre texte. Il n'y a pas de vue « blocs de N éléments » qui se lise comme le
reste. Le reste du programme ne sait pas que le tableau est découpé.

**A27. La virgule flottante en mode `fast` se choisit par fonction, pas par expression.**
`@float(fast)` (`annotations.md` l. 166-188) est une annotation sur toute la fonction.
Un noyau qui veut un seul `fma` relâché doit isoler sa partie dans une fonction à part.
Ce n'est pas faux, mais c'est une décision de découpage imposée par la syntaxe.

**A28. Le point fixe se fait à la main.** `examples/mario/src/entities/player.axle`
déclare `pub(crate) x : i32;`, des positions en « subunits » fixées par `config::fp`,
et chaque produit décale à la main. La langue n'a pas de type pour un format Q.
L'exemple phare doit donc deviner la convention, et le compilateur ne la connaît pas.

**Bilan de l'audit.** Le fil rouge est le même pour presque tous les points : un même
fait (une conversion, un débordement, une adresse, un masque, un layout, une annotation)
a plusieurs graphies, et la graphie choisie ne dit pas toujours ce que le compilateur fera.
Les bonnes idées (fenêtres, `T.clamp`, `mut`/`own` à l'appel, `unsafe` repérable) sont
déjà là. Il faut les étendre, pas en ajouter.

---

## 2. Principes directeurs (hiérarchisés)

1. **Une intention, une graphie.** Pour chaque fait matériel (conversion, débordement,
   adresse, masque, layout, vectorisation), il existe une seule écriture. `as` ne veut
   dire qu'une chose. Corrige A1, A6, A12, A14, A16, A24.

2. **Une annotation ne se tait pas.** Une demande de transformation rapporte si elle
   est suivie, et `must` fait échouer la compilation avec la raison. Corrige A10, A11, A21.

3. **Les preuves vivent dans les types.** Une borne est une fenêtre `i32<a..b>` que le
   compilateur tient, et un diviseur ou un indice qui porte sa fenêtre n'a plus de garde
   à l'exécution. Corrige A15, et renforce l'idée déjà en place.

4. **`unsafe` est un contrat de signature, pas une couture.** Une fonction qui exige
   l'unsafe le dit dans sa signature, et l'appelant ouvre un seul bloc. Un seul code
   d'erreur pour la règle. Corrige A2, A3, A7.

5. **Le layout se déclare, il ne se devine pas.** `@repr(C)`, `@repr(packed)`,
   `@align(N)` sont des annotations de type. `extern` reste à la frontière d'appel et
   ne sert plus à décrire un enregistrement. Corrige A7, A24.

6. **Une fonction qui agit sur une valeur a un receveur.** Accès non vérifiés et
   lecture de mots deviennent des méthodes du tableau ou du buffer. Règle maison
   (CONV-041) étendue à la surface publique. Corrige A4.

7. **Un nom, un sens de séparation.** `nom: valeur` pour tout argument nommé (appel,
   annotation, littéral), `=` seulement pour l'affectation et le défaut de champ. Corrige
   A8, A9, A19.

8. **Le vecteur est la surface primaire, la boucle scalaire est un sucre vérifiable.**
   Un `for` peut avancer par pas (`step`), et une boucle scalaire et une boucle vectorielle
   partagent une même forme de tête. Corrige A11, A25, A26.

9. **Une conversion se range selon ce qu'elle peut perdre.** `as` ne change jamais la
   magnitude (élargissement, entier vers flottant, bit-cast, pointeur). Une réduction de
   plage nomme sa politique (`T.from`, `T.clamp`, `T.exact`). Corrige A1, A16.

10. **Le compilateur explique ses refus de performance.** Une boucle qui reste scalaire
    sous `must` donne la raison, et chaque refus dit quelle forme il faudrait écrire.
    Ce principe n'a pas de coût de syntaxe, seulement de diagnostic. Il s'appuie sur le
    journal de décisions de sema.

---

## 3. La syntaxe proposée, construit par construit

Chaque construction donne l'état actuel, la proposition, la justification DX, et ce qui
passe au compilateur. Les exemples sont des fragments ; le programme complet est dans
`scratch.axle`.

### C1. Conversions numériques : `as` pour ce qui garde la magnitude, `T.clamp` pour le reste

**Actuel** (`tour.md` l. 737-746, 765-778) :

```axle
let n : i16 = (x * 32767.0) as i16;    // sature, tronque, « says nothing »
let k : i32 = r.truncToInt();          // quatrième spelling de la même conversion
let w : i64 = small as i64;            // élargissement, correct
```

**Proposition** :

```axle
let n : i16 = i16.clamp(x * 32767.0);  // tronque vers zéro, borne au bord de i16
let k : i32 = i32.clamp(r.round());    // l'arrondi est nommé, la politique aussi
let f : f32 = count as f32;            // entier vers flottant : `as` reste permis
let w : i64 = small as i64;            // élargissement : `as` reste permis
let c : i8 | null = i8.from(200);      // hors plage : null, rien de silencieux
```

Règle : `as` est permis quand la magnitude est conservée (élargissement, entier vers
flottant, flottant vers flottant, bit-cast de même largeur, cast de pointeur). Une
réduction de plage (entier plus étroit, flottant vers entier) refuse `as` et renvoie
vers `T.from`, `T.clamp` ou `T.exact`, avec le hint écrit.

**Justification DX.** On ne lit plus une conversion et on ne devine plus sa politique :
le mot `clamp` dit « borne », `from` dit « peut être absent », `exact` dit « abort ».
Le lecteur n'a plus à savoir ce que `as` fait selon le type source.

**Ce qui passe au compilateur.** Une conversion de plage est un appel nommé dont la
politique est une constante de sema. Codegen lit la politique, il ne la redérive pas
(CONV-001). Le coût : `as` refusé sur réduction. Les samples concernés doivent être
réécrits (section 6).

### C2. Débordement par fonction : `@overflow(...)`, et les méthodes d'intention pour un seul appel

**Actuel** (`tour.md` l. 643-656) :

```axle
fn accumulate(a : u8, b : u8) : u8 {
    return a.saturatingAdd(b);         // répété à chaque opération
}
```

**Proposition** :

```axle
@overflow(saturate)
fn accumulate(a : u8, b : u8) : u8 {
    return a + b;                      // sature, dans toute la fonction
}

@overflow(trap)
fn checksum(parts : u32[]) : u32 {     // débordement = arrêt, pour un test
    var sum : u32 = 0;
    for (p of parts) { sum = sum + p; }
    return sum;
}
```

Les trois modes sont `wrap` (défaut, inchangé : « wraps in every build »), `saturate`,
`trap`. La méthode `a.wrappingAdd(b)` reste pour un seul appel qui doit se lire comme
tel. Une annotation sur une fonction s'applique à ses opérations et à celles des
fonctions qu'elle appelle en ligne.

**Justification DX.** Un noyau de traitement de signal dit son comportement en une
ligne, au lieu de répéter une méthode dans chaque expression. Le mode `trap` donne un
outil de débogage sans changer la compilation de production.

**Ce qui passe au compilateur.** `saturate` et `trap` se traduisent en intrinsèques
`sadd.sat` ou en test explicite, stampés par sema sur chaque opération arithmétique
(CONV-001). Le mode `wrap` reste le défaut et ne change rien au code existant.
Coût : le mode `trap` ajoute un test par opération, donc il ne doit pas être le défaut.

### C3. Fenêtres et preuves : diviseur `i32<1..>`, indice `i32<0..N>`

**Actuel** (`arithmetic.md` et `tour.md` l. 248-263) : une garde à l'exécution, élidée
quand le compilateur la prouve ; le programmeur n'écrit pas le fait.

```axle
fn mean(total : i32, count : i32) : i32 {
    if (count == 0) { return 0; }      // garde écrite à la main, répétée
    return total / count;
}
```

**Proposition** :

```axle
fn mean(total : i32, count : i32<1..>) : i32 {
    return total / count;              // pas de garde : le type porte la preuve
}

fn caller(total : i32, n : i32) : i32 {
    if (n >= 1) {
        return mean(total, n);         // `n` est restreint à 1.. dans le corps du if
    }
    return 0;
}

fn lookup(table : i32[4], i : i32<0..4>) : i32 {
    return table[i];                   // indice prouvé : pas de contrôle de borne
}
```

Une fenêtre ouverte (`1..`, `..10`) est ajoutée à la forme existante (`0..28`). Une
fenêtre fermée sur un tableau fixe `T[N]` est prouvée par construction. Un tableau
dynamique `T[]` ne peut pas porter une fenêtre liée à sa longueur, donc sa garde reste.

**Justification DX.** Le contrat « ce diviseur n'est jamais nul » figure dans la
signature, et l'appelant doit le prouver une fois, au lieu que chaque division porte
sa garde. Un lecteur sait tout de suite pourquoi la division ne peut pas abort.

**Ce qui passe au compilateur.** La fenêtre existe déjà pour les magasins (`E0820`,
`tour.md` l. 268-275). Il faut en étendre l'emploi aux paramètres de division et aux
indices de tableau fixe. Le compilateur refuse `E0820` si la preuve manque. Coût : une
fenêtre ouverte est un nouveau cas de l'analyse de bornes ; l'élision de garde doit
lire la fenêtre du type au lieu de la déduire du tracé.

### C4. Pointeurs : arithmétique en éléments, `p.champ`, `&place`, et `.addr` en lecture seule

**Actuel** (`ffi.md` l. 164, 391 ; `exporting.md` l. 52) :

```axle
unsafe {
    let base : i64 = xs as i64;
    let p : ptr<f64> = (base + i * 8) as ptr<f64>;   // taille à la main
    acc = acc + (*p) * (*p);
    let v : Vec3 = (*a).x;                           // déréférence pour un champ
    qsort((&xs[0]) as ptr, 4, 4, cmpI32);            // & absent de la table
}
```

**Proposition** :

```axle
unsafe {
    let p : ptr<f64> = &xs[0];          // adresse d'un élément : ptr<f64>, sans cast
    let q : ptr<f64> = p + i;           // + en ÉLÉMENTS, la taille est celle de T
    acc = acc + q[0] * q[0];            // p[i] est *(p + i)
    let x : f64 = a.x;                  // champ d'un ptr<Struct>, sans déréférence
    let addr : u64 = q.addr;            // seule voie vers l'entier, en lecture
    let r : ptr<u8> = q as ptr<u8>;     // cast explicite pour réinterpréter
    qsort(&xs[0] as ptr, 4, 4, cmpI32); // `as ptr` reste la frontière opaque
}
```

Règle : `ptr<T> + n` avance de `n` éléments. On ne convertit un pointeur en entier que
par `.addr`, en lecture. `&place` est l'opérateur d'adresse : il ajoute une ligne à la
table des opérateurs (`tour.md` l. 664-680).

**Justification DX.** Le pas est porté par le type, donc l'erreur de taille disparaît.
`p + i` lit comme un indice, et `a.x` lit comme sur un objet. Le lecteur voit
l'adresse, et voit que l'entier sort du pointeur seulement pour être lu.

**Ce qui passe au compilateur.** `p + n` se lowering en GEP typé (codegen connaît
l'élément, pas de `i64`). `.addr` est une lecture de `ptrtoint`, réservée à l'unsafe.
Le gate E0707 couvre les trois nouvelles formes sans code d'erreur nouveau. Coût :
ajouter `&` comme préfixe sur une place, et la règle que `ptr<T>` n'a pas d'arithmétique
en octets (il faudrait un `ptr<u8>` explicite pour cela).

### C5. `unsafe fn` : le contrat dans la signature

**Actuel** (`compile_pass/unsafe/ptr_index_write_through_param.axle`, `ffi.md` l. 212) :

```axle
fn fill(buf : ptr<i8>, n : i64) : void {
    var i : i64 = 0;
    unsafe {                           // contrat répété dans le corps
        while (i < n) {
            buf[i] = 20;
            buf[i] = buf[i] + 1;
            i = i + 1;
        }
    }
}

fn main() : i32 {
    let raw : ptr = libc_malloc(2);
    unsafe {                           // second bloc, pour l'appel
        fill(raw as ptr<i8>, 2);
    }
    libc_free(raw);
    return 0;
}
```

**Proposition** :

```axle
unsafe fn fill(buf : ptr<i8>, n : i64) : void {
    var i : i64 = 0;
    while (i < n) {                    // le corps est un contexte unsafe entier
        buf[i] = 20;
        buf[i] = buf[i] + 1;
        i = i + 1;
    }
}

fn main() : i32 {
    let raw : ptr = libc_malloc(2);
    unsafe {
        fill(raw as ptr<i8>, 2);       // un seul bloc, à l'endroit où le contrat est tenu
    }
    libc_free(raw);
    return 0;
}
```

Règles. Le corps d'une `unsafe fn` est un contexte unsafe. Appeler une `unsafe fn`
exige un contexte unsafe, c'est-à-dire un bloc `unsafe { }` ou le corps d'une autre
`unsafe fn`. Un `extern "C" fn` est une `unsafe fn` implicite, puisque sa signature n'est
pas vérifiée par le lieur (`ffi.md` l. 609-611).

**Justification DX.** Le lecteur sait avant de lire le corps qu'il y a un contrat
à tenir. Le bloc `unsafe` marque l'endroit où l'on le tient, et non chaque ligne
risquée. Un grep sur `unsafe fn` donne la surface d'API à auditer.

**Ce qui passe au compilateur.** Un drapeau `unsafe` sur la fonction, stampé par sema,
et un seul code d'erreur pour l'appel hors contexte (aujourd'hui `E0707` et `E0708`).
Coût : migrer les samples dont le bloc unsafe est à l'intérieur d'une fonction (137
échantillons touchent `unsafe`, la migration peut se faire fichier par fichier).

### C6. Accès non vérifiés et lecture de mots : des méthodes du receveur

**Actuel** (`ffi.md` l. 215-284) :

```axle
fn dot(a : f64[], b : f64[], n : i64) : f64 {
    var acc : f64 = 0.0;
    unsafe {
        while (i < n) {
            acc = acc + getUnchecked(a, i) * getUnchecked(b, i);   // fonction libre
        }
    }
    return acc;
}

fn header(mut buf : u8[]) : i32 {
    let magic : u32 = getU32BE(buf, 0);
    setU32BE(buf, 8, magic);
    return getU16LE(buf, 4) as i32;
}
```

**Proposition** :

```axle
fn dot(a : f64[], b : f64[], n : i64) : f64 {
    var acc : f64 = 0.0;
    unsafe {
        while (i < n) {
            acc = acc + a.getUnchecked(i) * b.getUnchecked(i);     // méthode du tableau
        }
    }
    return acc;
}

fn header(mut buf : u8[]) : i32 {
    let magic : u32 = buf.getU32BE(0);
    buf.setU32BE(8, magic);
    return buf.getU16LE(4);            // u16 vers i32 : élargissement, implicite
}
```

**Justification DX.** Le tableau est le sujet de la phrase : `buf.getU32BE(0)` se lit dans
l'ordre où l'on pense. Les méthodes se trouvent par complétion depuis la valeur, ce que
les fonctions libres ne permettent pas. C'est la règle CONV-041 appliquée à la surface
publique.

**Ce qui passe au compilateur.** Les méthodes de `T[]` pour les accès bruts sont des
intrinsèques de la même famille que les méthodes de tableau existantes. Rien ne change
pour le lowering : seule la forme de l'appel change. Migration mécanique : 19 échantillons
utilisent ces accesseurs.

### C7. Layout : `@repr(C)`, `@repr(packed)`, `@align(N)`, et `sizeof<T>()` / `offsetof<T>(f)`

**Actuel** (`ffi.md` l. 286-360) :

```axle
extern "C" struct MSG {
    hwnd    : i64;
    message : u32;
}

@layout(packed)
extern "C" struct BmpHeader {
    magic : u16;
    size  : u32;
}

fn field_address(base : i64) : i64 { return base + offsetof(MSG, message); }
fn record_size() : i32 { return sizeof<MSG>() as i32; }
```

**Proposition** :

```axle
@repr(C)
struct MSG {
    hwnd    : i64;
    message : u32;
}

@repr(C, packed)
struct BmpHeader {
    magic : u16;
    size  : u32;
}

@align(32)
struct Lanes8 {
    data : f32[8];
}

fn fieldAddress(base : i64) : i64 { return base + offsetof<MSG>(message); }
fn recordSize() : i32 { return i32.clamp(sizeof<MSG>()); }
```

`extern` garde son rôle d'appel : `extern "C" fn`, `extern "C" from "lib" { }`, et le
type fonction `extern "C" (A) => R`. L'entité qui décrit un enregistrement porte
`@repr`. `sizeof<T>()` et `offsetof<T>(champ)` s'écrivent avec les chevrons, comme les
autres arguments de type (`make<i32>()`, `Box<T>`).

**Justification DX.** Le lecteur sait que le type est une promesse de layout en lisant
l'annotation, et non en cherchant `extern` qui sert trois choses. `@align` est enfin
exprimable, ce qui sert les loads alignés et les tampons de SIMD (A26, C10).

**Ce qui passe au compilateur.** `@repr(C)` est le drapeau que sema lit pour désactiver
le réordonnancement par alignement (aujourd'hui déduit de `extern`). `@align(N)` est une
contrainte d'alignement stampée sur le type et lue par codegen. L'erreur `E0752` (layout
non promis) reste, et `E0751` (`@layout` sans `extern`) disparaît au profit d'une seule
règle : `@repr(packed)` sur un type sans `@repr(C)` est refusé. Coût : deux annotations à
migrer, `extern "C" struct` et `@layout`, dans toutes les pages.

### C8. Grammaire unique des annotations

**Actuel** (`annotations.md` l. 36-40, 113-126, 139-165) : trois formes de clé-valeur, deux
familles, et un mot nu qui n'est pas une annotation.

**Proposition** :

```text
@nom                        marqueur seul                   @vectorize  (seul, vaut may)
@nom(mot)                   axe fermé, un mot              @float(fast), @heat(cold)
@nom(valeur)                un argument positionnel        @unroll(4), @align(32)
@nom(clé: valeur, …)        arguments nommés               @vectorize(must, width: 8)
                                                           @link(symbol: "write")
                                                           @target(os: windows)
```

Règles. La clé est toujours suivie de `:`. Un axe est un mot pris dans un ensemble fermé.
Une annotation réservée à la stdlib (`@wait`) est écrite dans la même grammaire, avec
une marque d'interdiction visible dans la liste de référence, et non un refus de
syntaxe.

**Justification DX.** Un seul séparateur pour « ce nom reçoit cette valeur », celui qui
sert aussi aux arguments nommés d'appel (`checker(size: 128)`) et aux littéraux de struct
(`Point { x: 1 }`). Le lecteur apprend une règle au lieu de trois.

**Ce qui passe au compilateur.** Le parseur ne change pas la forme : il lit `(nom, valeur)`.
Les annotations `@link`, `@target` et `@vectorize` changent de séparateur. Une liste de
référence unique (le registre) donne les axes et les clés. Coût : une migration des
annotations existantes (`@link(symbol = …)` dans 40-80 échantillons, à vérifier).

### C9. Vectorisation : `must`, `may`, `off` au lieu de « demander »

**Actuel** (`annotations.md` l. 41-47, 62-95) :

```axle
@vectorize                        // demande, ne garantit rien
for (i of 0..n) { out[i] = a[i] + b[i]; }

@vectorize(disable)               // le nom dit « désactiver »
for (i of 0..n) { state = state * 31 + table[i]; }
```

**Proposition** :

```axle
@vectorize(must)                  // échoue à la compilation si la boucle n'est pas vectorisée
for (i of 0..n) { out[i] = a[i] + b[i]; }

@vectorize(may, width: 8)         // essaie, avec une largeur fixée, sans échec
for (i of 0..n) { out[i] = a[i] * b[i]; }

@vectorize(off)                   // reste scalaire, dit intention
for (i of 0..n) { state = state * 31 + table[i]; }
```

Un refus sous `must` porte la raison et la forme à écrire :

```text
error[E????]: this loop cannot be vectorised
  --> src/mix.axle:12:9
   |
12 |     d[i] = a[i] / x;
   |            ^^^^^^^^ a division by a runtime value may trap on an element the scalar loop never reaches
   = hint: divide by a literal, or write the lane loop with `f32x8`, or drop `must` to keep the scalar loop
```

Le code d'erreur est à créer ; je ne le numérote pas. Les raisons sont celles que la
réécriture de sema connaît déjà (`simd.md` l. 570-586).

**Justification DX.** Une annotation dit ce qu'elle exige. Le lecteur qui écrit
`must` sait qu'il aura une erreur s'il sort de la forme reconnue, et ne découvre plus la
régression à la mesure. `off` lit mieux que `disable` pour une intention.

**Ce qui passe au compilateur.** `must` demande à sema de vérifier que la réécriture
s'applique, ou à codegen de lire le résultat de LLVM. Le journal de décisions de sema
donne déjà les raisons de refus (`axle_sema_decisions`). Coût : le refus LLVM n'est pas
toujours explicable ; pour `must` sur la vectorisation LLVM, il faut une analyse
supplémentaire. Solution pragmatique : `must` ne vaut que pour la réécriture de sema, ce
qui est ce que la doc promet déjà.

### C10. Masques : un type à part, et des accesseurs de vecteur alignés

**Actuel** (`simd.md` l. 166-213, 229-241) :

```axle
fn lanewiseMin(a : i32x8, b : i32x8) : i32x8 {
    return i32x8.select(a.lt(b), a, b);   // a.lt(b) est un i32x8
}

fn lanesAbove(v : u32x8, limit : u32) : i32 {
    return v.gt(u32x8.splat(limit)).movemask();
}
```

**Proposition** :

```axle
fn lanewiseMin(a : i32x8, b : i32x8) : i32x8 {
    let below : Mask<i32x8> = a.lt(b);     // une comparaison donne un masque
    return below.select(a, b);             // le masque porte son sélecteur
}

fn lanesAbove(v : u32x8, limit : u32) : i32 {
    return v.gt(u32x8.splat(limit)).movemask();
}

fn clipHigh(p : ptr<f32>, n : i32, limit : f32) : void {
    let hi : f32x8 = f32x8.splat(limit);
    for (i of 0..n step 8) {
        let v : f32x8 = f32x8.loadAligned(p, i);   // alignement exigé et vérifié
        let over : Mask<f32x8> = v.gt(hi);
        if (over.any()) {                          // test de masque, pas de calcul sur entier
            over.select(hi, v).storeAligned(p, i);
        }
    }
}
```

`Mask<V>` est un type distinct de `V`. Il porte `select`, `movemask`, `any`, `all`. Un
masque n'accepte pas d'opération arithmétique : `mask + v` est refusé.

**Justification DX.** Un masque ne s'additionne pas à un vecteur. Le lecteur voit le
type de la comparaison, et son usage est porté par le nom. L'alignement se lit dans le
nom de la méthode, et le compilateur garde la promesse.

**Ce qui passe au compilateur.** `Mask<V>` est un type HIR distinct, lowering vers
`<N x i1>` ou vers le motif de bits actuel. Le coût est réel : un nouveau type HIR, donc
une passe de vérification de forme et un champ de sérialisation (les règles de
`CURRENT_SCHEMA_VERSION` s'appliquent si la stdlib en dépend).

### C11. Boucles : le pas `step`, et une seule forme de compteur

**Actuel** (`simd.md` l. 593-600, `tour.md` l. 515-517) :

```axle
var i : i32 = 0;                   // le compteur est écrit à part
while (i < n) {
    d[i] = s[i] * k;
    i = i + 1;                     // la vectorisation exige cette forme exacte
}
```

**Proposition** :

```axle
for (i of 0..n) {                  // forme de référence, vectorisable
    d[i] = s[i] * k;
}

for (i of 0..n step 8) {           // pas constant, la forme des noyaux par blocs
    f32x8.load(s, i).storeAligned(d, i);   // charge et range un bloc entier
}

while (cond) {                     // non compté : jamais réécrit
    …
}
```

Le pas est une constante littérale ou une constante de fichier. `step` est refusé
si le pas est nul ou négatif. Le `while` n'est plus une forme de vectorisation : il ne
sert que pour les boucles qui ne sont pas comptées.

**Justification DX.** Une seule tête de boucle compte. Le pas se voit à la lecture, et
on n'a plus besoin de savoir que le compteur doit être déclaré au-dessus de la boucle.

**Ce qui passe au compilateur.** `step k` est une variante de la boucle de plage ; sema
la décrit comme une plage et un pas, et la réécriture vectorielle reconnaît le pas
constant. Coût : un nouveau champ de pas dans l'HIR de boucle, à répercuter dans
`for_of_range`. Le `while` compté continue d'être réécrit pendant la transition.

### C12. Le noyau par blocs et sa queue, écrits à la main

**Actuel** (`simd.md` l. 340-352, le `dot` sur deux blocs de quatre, indices écrits à la main) :

```axle
fn dot(a : f64[8], b : f64[8]) : f64 {
    let va0 : f64x4 = f64x4.load(a, 0);
    let vb0 : f64x4 = f64x4.load(b, 0);
    let acc1 : f64x4 = va0.fma(vb0, acc);
    // … et ainsi de suite, un bloc à la main
}
```

**Proposition** :

```axle
@float(fast)
fn dot(a : f64[], b : f64[], n : i32) : f64 {
    var acc : f64x4 = f64x4.splat(0.0);
    let full : i32 = n - n % 4;                       // la partie multiple de quatre
    for (i of 0..full step 4) {
        acc = f64x4.load(a, i).fma(f64x4.load(b, i), acc);
    }
    var total : f64 = acc.sum();
    for (i of full..n) {                              // la queue, écrite en clair
        total = total + a[i] * b[i];
    }
    return total;
}
```

**Justification DX.** Le découpage est visible : le corps vectoriel, puis la queue
scalaire. Un lecteur qui ne connaît pas SIMD voit une boucle et une fin de boucle. Un
lecteur qui connaît SIMD voit le bloc et son reste.

**Ce qui passe au compilateur.** Rien de nouveau : `step`, `load` et `fma` existent.
C'est une écriture. L'intérêt est de rendre la forme scalaire et la forme vectorielle
identiques en structure.

### C13. Allocation : `new T[n]` zéroïsé, `uninit` seulement en unsafe

**Actuel** (`ffi.md`, `concept-index.md` l. 72-73, E0787) : `new unzeroed T[n]` dans
`unsafe { }`.

```axle
unsafe {
    let buf : f32[] = new unzeroed f32[n];
}
```

**Proposition** :

```axle
let zeroed : f32[] = new f32[n];                  // zéroïsé par défaut, sûr
unsafe {
    let raw : f32[] = new f32[n] uninit;          // non initialisé, à remplir avant lecture
}
```

Le mot `uninit` se lit comme le contraire de « zéroïsé », et non comme un modificateur
de type. Il n'est permis qu'en contexte unsafe, comme aujourd'hui.

**Justification DX.** Le mot `unzeroed` ne dit pas le danger. `uninit` le dit. Le
modificateur se place après la taille, au même endroit que les autres attributs de
l'expression d'allocation.

### C14. Multi-noyaux et concurrence de boucle : à ne pas introduire maintenant

**Proposition en attente, non retenue dans scratch.** `parallel for (i of 0..n)
@reduce(+ : total)` exigerait une preuve d'absence de course sur les écritures
indexées, et la langue n'a pas encore d'analyse de ce genre. Le coût de la preuve est
plus grand que le gain de syntaxe. Je le signale parce que les lecteurs SIMD vont le
demander. La réponse actuelle (`spawn`, `Thread::run`, `Shared`, `synchronized`) reste
la bonne tant que la preuve manque.

### C15. Point fixe : un type à part, à évaluer

**Idée, non retenue dans scratch.** `examples/mario` simule un point fixe avec `i32`
et `config::fp` (A28). Un type `fix16` (ou `i32<Q16>`) porterait le format, et les
produits sortiraient décalés par le compilateur. Le coût est élevé : c'est un nouveau type
numérique, avec sa règle de débordement (C2) et de conversion (C1). Je le garde comme
piste, et je n'écris pas de syntaxe dans `scratch.axle`.

---

## 4. Table de cohérence : ce qui s'écrit pareil partout

| Fait | Écriture actuelle (pluriel) | Écriture proposée (unique) |
|---|---|---|
| Argument nommé, annotation, littéral de struct | `f(size: 1)`, `@vectorize(width: 8)`, `@link(symbol = …)`, `Point { x: 1 }` | `nom: valeur` partout ; `=` seul pour l'affectation et le défaut de champ |
| Conversion numérique | `as`, `truncToInt()`, `floorToInt()`, `T.from`, `T.clamp`, `T.exact` | `as` pour la magnitude conservée ; `T.from`, `T.clamp`, `T.exact` pour le reste |
| Débordement | `+` (wrap), `wrappingAdd`, `saturatingAdd`, `checkedAdd` | `@overflow(...)` par fonction ; méthodes d'intention pour un seul appel |
| Accès non vérifié | `p[i]`, `*p`, `getUnchecked(a, i)`, `getU32BEUnchecked` | `p[i]` / `*p` sur pointeur ; `a.getUnchecked(i)`, `buf.getU32BEUnchecked(o)` sur tableau |
| Lecture de mots | `getU32BE(buf, 0)` (libre) | `buf.getU32BE(0)` (méthode) |
| Gate unsafe | `unsafe { }` seul ; `E0707`, `E0708`, `E0763` | `unsafe fn` + `unsafe { }` ; un code par règle, à regrouper |
| Layout | `extern "C" struct`, `@layout(packed)`, `sizeof<T>()`, `offsetof(T, f)` | `@repr(C)`, `@repr(C, packed)`, `@align(N)` ; `sizeof<T>()`, `offsetof<T>(f)` |
| Producteur SIMD et opération | `f32x8.load(buf, i)`, `v.store(buf, i)` | `f32x8.load` / `f32x8.loadAligned` (type) ; `v.store` / `v.storeAligned` (valeur), symétrie de nom |
| Résultat de comparaison | `iWxL` (un entier) | `Mask<V>` (un type) |
| Vectorisation de boucle | `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)` | `@vectorize(must \| may \| off, width: N)` |
| Pas de boucle | absent (`while` avec compteur) | `for (i of a..b step k)` |
| Liaison d'un FFI | `@link(symbol = "x")`, `extern "C" from "lib"` | `@link(symbol: "x")` ; `extern "C" from "lib"` inchangé |
| Annotation d'axe | `@float(fast)`, `@heat(cold)`, `@inline(always)` | inchangé (mot fermé, entre parenthèses) |
| Fonction libre sur une valeur | `text::f64ToString(x)`, `getUnchecked(a, i)` | méthode quand il y a un sujet ; module pour les fonctions sans sujet |
| Type argument | `Box<i32>`, `make<i32>()`, `sizeof<T>()`, `offsetof(T, f)` | `<…>` partout ; `offsetof<T>(f)` |
| Initialisation de struct | `Point { x: 1 }` | inchangé |
| Séparateur de champs | `;` ou `,` | `;` seul (règle de la doc, `tour.md` l. 88) |
| Erreur de contrat | `E0001` (fourre-tout) | un code par cause, à minter (voir A21) |

---

## 5. Ce que je SUPPRIME et ce que j'AJOUTE

### 5.1 Supprimé

1. **`extern "C" struct` et `extern "C" class`** : remplacés par `@repr(C)` (C7). `extern`
   ne décrit plus un enregistrement.
2. **`@layout(packed)` et l'erreur `E0751`** : remplacés par `@repr(C, packed)` (C7).
3. **`getUnchecked(arr, i)`, `setUnchecked(arr, i, v)`, `getU32BE(buf, o)`, `setU32BE(buf, o, v)`
   et leurs variantes** : des méthodes du tableau ou du buffer (C6).
4. **`(*a).x` pour un champ de pointeur de struct** : `a.x` (C4).
5. **`(base + i * 8) as ptr<T>` comme idiome d'arithmétique** : `p + i`, en éléments (C4).
6. **Le cast `as` pour une réduction de plage** : `T.clamp`, `T.from`, `T.exact` (C1).
7. **Les méthodes `truncToInt()`, `floorToInt()`, `ceilToInt()`** : `T.clamp(x)` pour la
   troncature vers zéro, et `T.clamp(x.round())` pour l'arrondi. `x.round()`, `floorToInt()`
   et `ceilToInt()` renvoient un `i64` qui sature (`tour.md` l. 739-742) ; la conversion vers
   un type plus étroit passe par `T.clamp`.
8. **`@vectorize(disable)`** : `@vectorize(off)` (C9).
9. **Le `while` comme seule forme de pas** : `for ... step` (C11). Le `while` compté
   perd sa réécriture automatique en mode `must`.
10. **`Async::all` comme second chemin de `await all`** (A23). Non traité en détail ici,
    c'est la lentille concurrence qui tranche.
11. **`let mut`** : déjà absent du langage, il reste à corriger dans `simd.md` l. 595 (A13 de la doc).
12. **Les nombres magiques dans les exemples** (A18) : `KEY_LEFT` en constante et motif
    de constante, pas `75`.

### 5.2 Ajouté

1. **`unsafe fn`**, avec le contrat dans la signature (C5).
2. **`@overflow(wrap | saturate | trap)`** par fonction (C2).
3. **Fenêtres ouvertes `i32<1..>` et fenêtres sur indices de tableau fixe** (C3).
4. **`p + n` en éléments, `&place`, `p.champ`, `q.addr` en lecture** (C4).
5. **`Mask<V>`** et ses accesseurs (`select`, `movemask`, `any`, `all`) (C10).
6. **`f32x8.loadAligned`, `storeAligned`, `@align(N)`** (C7, C10).
7. **`for (i of a..b step k)`** (C11).
8. **`@vectorize(must | may | off)` et son diagnostic de refus** (C9).
9. **`@repr(C)`, `@repr(C, packed)`, `@align(N)`** (C7).
10. **`new T[n] uninit`, réservé à l'unsafe** (C13).
11. **Une grammaire unique des annotations, avec un registre** (C8).
12. **`&place` dans la table des opérateurs** (A6).
13. **`T.clamp` sur un flottant** : tronque vers zéro et borne. Aujourd'hui `T.clamp`
    n'accepte que des entiers (`tour.md` l. 773-778), et `T.from` accepte déjà un flottant
    (l. 780). Cette extension rend `T.clamp` complet pour la conversion vers l'entier (C1).

---

## 6. Risques, objections, et ce qui coûte cher à implémenter

**R1. `as` cesse d'être un cast universel.** C'est le changement le plus lourd en
nombre de sites, mais le moins risqué en sémantique. Le refus est un nouveau diagnostic
et la migration est mécanique : `as` vers un type plus étroit devient `T.clamp`. Le corpus
compte environ 574 échantillons qui contiennent un `as` vers un type entier (ce chiffre
inclut les élargissements, qui restent permis). Les conversions de plage sont une
fraction plus petite, à mesurer par un script avant de décider.

**R2. `unsafe fn` change la visibilité d'un contrat.** Une fonction qui écrit
`*p` devient `unsafe fn`, et chaque appelant doit ouvrir un bloc. Ce n'est pas faux,
mais une bibliothèque qui n'expose que des fonctions sûres devra le justifier. Les
137 échantillons qui touchent `unsafe` doivent être relus, pas seulement migrés, car
certains blocs couvrent plus que ce qu'ils déclarent.

**R3. `@overflow(trap)` coûte à l'exécution.** Un test par opération n'est pas
gratuit, et le mode est donc réservé au débogage. Le défaut `wrap` ne change pas. Le
risque : un utilisateur qui met `trap` en production et mesure une régression. La doc
doit le dire sur la ligne de l'annotation.

**R4. Les fenêtres ouvertes demandent une analyse de bornes plus forte.** Aujourd'hui
l'analyse traite les fenêtres fermées `0..28` et la propagation de gardes (`tour.md`
l. 277-283). Une fenêtre ouverte `1..` sur un diviseur demande que le compilateur
prouve la borne inférieure à chaque appel, y compris à travers une fonction. Le coût
est proportionnel à la profondeur de l'analyse interprocédurale, qui existe déjà en partie
(`bounds-checks.md`). Risque de faux refus : un programmeur qui écrit une garde qui est
exacte mais que le compilateur ne peut pas suivre verra `E0820`.

**R5. `Mask<V>` est un nouveau type HIR.** Il faut le faire passer dans les passes de
vérification, dans la sérialisation de la stdlib si un masque traverse une frontière de
module, et dans le LSP (hover, complétion). Ce n'est pas trivial : la règle
« `CURRENT_SCHEMA_VERSION` » s'applique dès qu'un champ sérialisable apparaît.

**R6. `must` ne peut pas tout vérifier.** Sous la réécriture de sema, le compilateur sait
ce qu'il fait. Sous LLVM, il ne sait qu'après coup. Je propose que `must` ne porte que
sur la réécriture de sema, qui est ce que la doc promet déjà (`simd.md` l. 444-447). Un
utilisateur qui voudrait un `must` sur LLVM devra accepter une sémantique plus floue.

**R7. Le pas `step` touche le HIR de boucle.** La forme `for_of_range` est partagée par
les tableaux, les conteneurs et les itérateurs de classe (`tour.md` l. 534-547). Ajouter
un pas doit laisser les autres formes inchangées. Le risque : une régression sur
`for ... of` d'un conteneur. C'est couvert par les samples `loops/for_of_*`.

**R8. La migration des annotations `key = value` vers `key: value` a un coût de diff.**
Chaque échantillon et chaque page qui cite `@link(symbol = …)` change. Ce n'est
pas grave, mais c'est un commit de documentation qu'il faut faire en une fois, avec
`axle_doccheck`.

**R9. Changer `ptr<T> + n` en éléments est un changement de sémantique silencieux.**
Aujourd'hui, un code qui fait `p + 1` sur un `ptr<T>` n'existe pas (il n'y a pas
d'arithmétique). Donc il n'y a pas de programme à casser, mais un code qui écrit
`(p as i64 + 8) as ptr<T>` continue de marcher, et son auteur ne saura pas qu'il peut
écrire `p + 1`. Pas de régression, mais une occasion manquée à documenter.

**R10. Les objections que je prévois.**
- « `as` est explicite, pourquoi le changer ? » Parce qu'il a trois sens selon la source,
  et que la doc l'avoue (`tour.md` l. 778). Une écriture qui ment sur sa politique est
  pire qu'une écriture longue.
- « Un `Vec<T,N>` générique serait plus propre que `f32x8`. » Je ne le propose pas. Le
  nom `f32x8` porte la forme dans le nom, et un paramètre `N` ferait entrer une valeur
  dans le type (type dépendant) : coût élevé pour un gain de syntaxe faible.
- « `@vectorize(must)` est une annotation, pas une garantie. » C'est vrai pour LLVM,
  et c'est pourquoi `must` ne porte que sur la réécriture de sema (R6).

---

## 7. Top 10 des changements, par ordre d'impact

1. **Annotations qui ne se taisent plus** : `@vectorize(must | may | off)` avec un
   diagnostic qui dit la raison et la forme à écrire (C9, A10, A11). Impact : un auteur
   de noyau sait immédiatement si sa boucle est vectorisée, et le compilateur cesse de
   dépendre de l'ordre des mots.
2. **`unsafe fn`, un contrat dans la signature** (C5, A2, A3). Impact : un seul bloc
   par site d'appel, et une surface d'API auditable par un grep.
3. **Une politique de conversion par intention** : `as` pour la magnitude conservée,
   `T.clamp` / `T.from` / `T.exact` pour le reste (C1, A1). Impact : quatre graphies de
   la conversion flottant vers entier deviennent une, et la politique se lit au site.
4. **Pointeurs à éléments typés** : `p + n`, `&place`, `p.champ`, `q.addr` (C4, A5, A6).
   Impact : le fait qui causait les erreurs de taille disparaît, et `&` entre dans la table
   des opérateurs.
5. **Preuves dans les types** : diviseur `i32<1..>` et indice `i32<0..N>` (C3, A15).
   Impact : la garde de division devient une fonction de la signature, et l'élision
   cesse d'être une propriété invisible.
6. **Layout déclaré par annotation** : `@repr(C)`, `@repr(C, packed)`, `@align(N)`
   (C7, A7, A24). Impact : `extern` ne décrit plus qu'un appel, et l'alignement devient
   exprimable.
7. **Débordement par fonction** : `@overflow(wrap | saturate | trap)` (C2, A14).
   Impact : un noyau DSP écrit son comportement une fois, au lieu de répéter une méthode.
8. **Boucles à pas et blocs de SIMD lisibles** : `for (i of a..b step k)` et la forme
   bloc plus queue (C11, C12, A25, A26). Impact : la forme vectorielle et la forme
   scalaire ont la même structure, et le `while` compté cesse d'être une astuce.
9. **Masque typé** : `Mask<V>` avec ses accesseurs (C10, A12). Impact : une comparaison
   ne s'additionne plus à un vecteur, et `select` se lit sur le masque.
10. **Méthodes sur les tableaux et les buffers pour les accès bruts** : `a.getUnchecked(i)`,
    `buf.getU32BE(0)` (C6, A4). Impact : la règle CONV-041 devient visible dans la surface
    publique, et la complétion depuis la valeur fonctionne.

---

## 8. Les trois points où je pense que les autres experts se tromperont

1. **Ils garderont `as` et les méthodes d'intention en disant « c'est explicite, donc
   c'est bien ».** Le problème n'est pas l'explicite, c'est que `as` ne dit pas sa politique
   et que la doc l'avoue (`tour.md` l. 778). Une écriture explicite qui ne tient pas sa
   promesse est pire qu'une écriture plus longue qui la tient. Le coût de migration est
   réel (R1), mais il est mécanique, et le gain se lit au premier coup d'œil.

2. **Ils traiteront `@vectorize` comme un conseil à laisser au compilateur.** Pour un
   auteur de noyau, un conseil silencieux est un bug de performance qui ne se voit pas
   (A10). Ils proposeront peut-être une garantie au niveau de LLVM. Je pense qu'il faut
   rester à la réécriture de sema, qui est vérifiable et que la doc décrit déjà (R6).
   Un diagnostic qui explique suffit à faire changer la forme du texte.

3. **Ils voudront une généralisation : un `Vec<T,N>` générique, des fenêtres partout,
   un `parallel for`.** Chacune de ces idées est séduisante, et chacune coûte plus que
   son gain de lecture. Les noms `f32x8` restent lisibles, les fenêtres restent
   pour les entiers, et la concurrence de boucle exige une preuve que la langue n'a pas
   (C14). Le bon réflexe est de rendre les formes existantes cohérentes avant d'en
   ajouter une. Les trois points de la section 3 qui sont des ajouts réels (C2, C3, C10)
   ont un coût de compilateur clair ; les autres sont des écritures ou des migrations.
