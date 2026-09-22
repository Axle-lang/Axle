# Review Axle — v2, vue depuis trois projets

Base : **smalt** (127 fichiers), **voxel-axle** (83), **netaudit** (33).
243 fichiers `.axle`, 50 460 lignes, **28 605 lignes de code réel**.
Review du langage. La lib n'est regardée que comme témoin de ce que le langage impose.

> **Non triée.** Sa jumelle, la review vue depuis le seul dépôt `smalt`, a été
> vérifiée ligne à ligne — le résultat est
> [`review-axle-v2-triage.md`](review-axle-v2-triage.md), et la review brute a
> disparu avec le triage. Celle-ci porte un corpus plus large et n'a pas eu le
> même passage : **la parole de la review ne compte pas, le fichier cité compte**.
> Deux lignes de son tableau §0 ont déjà été prises en défaut contre l'arbre du
> 14 septembre 2026 et sont corrigées sur place ; les autres sont à vérifier
> avant d'être crues. Les constats qu'elle partage avec sa jumelle sont déjà
> tranchés dans le triage.

---

## 0. Ce qui a été résolu depuis la dernière fois — crédit honnête

| Ancien problème | État |
|---|---|
| Pas de pointeur de fonction C | **Résolu.** `extern "C" (ptr, u32, u64, i64) => i64`, un `fn` nommé dégrade au passage. La window procedure existe, `WM_CLOSE` est enregistré et non subi. |
| Pas de `repr(C)` | **Résolu.** `extern "C" struct` + `sizeof<T>()`. 53 records déclarés au lieu d'une table d'offsets. Le commit qui a fait ça est le plus rentable du projet. |
| Pas d'unsigned | **Résolu.** `u8`/`u16`/`u32`/`u64` existent et servent (194 sites). |
| Pas de threads | **Résolu.** `spawn`, `Task<T>`, `.join()`, `.isAlive()`. Mixer audio, moteur de lumière et rasteriseur tuilé sur des threads. |
| Pas de `defer` | **Résolu.** 53 sites. |
| Pas d'erreurs utilisables | **Résolu.** `exception`, `fn f() : T ! E`, `throw`, `catch e : T`, et l'opérateur `?`. Le constructeur peut échouer — plus d'objet zombie à tester. |
| Pas de libération vérifiée | **Résolu, et bien.** `Closeable` + E0511 : laisser tomber une ressource sans `close()` est une erreur de compilation. C'est mieux que Rust sur ce point précis (Rust libère, Axle *refuse d'oublier*). |
| Pas d'inférence de `let` | **Résolu**, mais quasi inutilisé — voir §2.1. |
| Pas d'interpolation de chaîne | **Résolu.** `"${e.message}"`, 168 sites, 6 concaténations restantes. |
| Pas de destructuring de tuple | **Résolu.** `let (winW, winH) = windowSize();` |
| Pas de méthodes sur primitives | **Résolu.** `.sqrt()`, `.min()`, `.floorToInt()`, `.toString()`. |
| `malloc<T>(n)` mal nommé | **Non résolu.** Toujours `malloc<i32>(n)`, 74 sites. |
| Pas de moins unaire sur expression | **Résolu** (vérifié 2026-09-14) : `-(a + b)` compile et s'évalue. §2.2 est caduc. |
| Trait comme type de champ | **Non résolu** (E0709). Contourné par un tableau à une case. Voir §1.1. |
| Pas d'arguments nommés | **Non résolu.** Voir §2.5. |
| Pas de génériques utilisateur | **Le langage les a** (vérifié 2026-09-14) : `class Box<T>` + `new Box<i32>(7)` compile et tourne. Le constat porte sur le corpus de smalt, pas sur le compilateur. §1.2 est à relire dans ce sens. |

C'est un bilan solide. Les critiques qui suivent sont ce qui reste, et elles ont changé de nature : avant c'était « le langage ne peut pas faire X », maintenant c'est « le langage fait X mais me fait écrire trois lignes là où une suffirait ».

---

## 1. Ce qui bloque encore structurellement

### 1.1 E0709 — un champ ne peut pas être typé par un trait
Documenté deux fois, avec le même contournement :

```axle
gen : dyn Generator[],      // held in a one-slot array: a trait-typed
                            // field cannot store a class implementer (E0709)
spawner : dyn MobSpawner[], // idem
```

Un tableau d'un élément pour stocker un objet. C'est la seule chose qui empêche un vrai système de plugins, un backend de rendu interchangeable, une liste hétérogène. Toute l'architecture « seams » de voxel — 64 traits, 67 `dyn` — bute sur ce mur au moment de ranger l'implémenteur quelque part. Il faut des trait objects stockables (`box<dyn T>` ou un `dyn T` par référence comptée).

### 1.2 Pas de génériques utilisateur
`ptr<T>`, `malloc<T>`, `sizeof<T>`, `Task<T>` existent — tous builtins. **Aucune classe, structure ou fonction générique n'est déclarée dans les trois projets.** Conséquences concrètes :

- pas de conteneur : `EventQueue`, `VoxStore`, `MeshBuf`, `BytePool`, `Endpoints`, `Hosts` réimplémentent chacun un tableau + un compteur + une politique de croissance ;
- `kmath/narrow.axle` existe uniquement parce que `Mem` ne couvre que 3 largeurs — l'auteur a dû écrire son propre accesseur typé pour `u16` et `f32`. Un `Buf<T>` générique aurait rendu ce fichier inutile ;
- pas de `Option<T>` / `Result<T,E>` possibles en bibliothèque.

Pour un langage qui vise le confort TS, c'est le plus gros manque restant après §1.1. Les deux vont ensemble : génériques + trait objects = on peut enfin écrire une stdlib.

### 1.3 Pas de closures
Zéro lambda dans 28 605 lignes. Les seuls `=>` sont des types de pointeurs de fonction et des bras de `match`. Donc : pas de `arr.map`, pas de `sort(by:)`, pas de callback interne, pas d'itérateur. C'est cohérent avec l'absence de génériques (sans les deux, `map` est inécrivable), mais c'est exactement ce qui manque pour que ça « ressemble à du TS ».

### 1.4 `T[]` inutilisable dans un chemin chaud — et c'est écrit noir sur blanc
`kernel/mem.axle` :

> *« an array carries a length and a bounds check per access, which is right for the library's own surfaces and wrong for the inner loop of a rasteriser that already proved the index »*

Résultat mesurable : **les deux projets performants abandonnent complètement les tableaux.** Le framebuffer, le z-buffer, les volumes de lumière, l'atlas, les buffers de maillage sont des `i64` nus manipulés par `Mem::realOf(base, i)` / `Mem::putRealOf`. 109 + 48 appels rien que pour ces deux-là, `base : i64` déclaré 59 fois comme champ.

C'est un aveu : **le langage n'a pas d'échappatoire au bounds-check, donc ses utilisateurs sortent du langage.** Un `i64` qu'on additionne à la main est strictement plus dangereux qu'un pointeur brut — plus de type, plus de largeur d'élément, aucune vérification, et l'auteur a dû écrire un commentaire de 12 lignes expliquant la différence entre `…At(base, off)` (octets) et `…Of(base, index)` (éléments) parce que c'est précisément là qu'on se trompe.

Ce qu'il faut, par ordre de préférence :
1. `arr.getUnchecked(i)` / `@nobounds { }` sur un bloc — l'échappatoire explicite ;
2. des slices typées (`T[a..b]`) pour ne pas repasser par une base ;
3. et surtout que l'optimiseur élimine le check quand la borne est prouvable (`for (i of 0..arr.len)` ne devrait jamais en payer un).

Tant que ce point n'est pas réglé, la promesse « optimisation totale du compilateur » n'est pas tenue : les programmes les plus rapides écrits en Axle sont ceux qui n'utilisent pas Axle.

### 1.5 Toujours pas de GPU
Inchangé, et c'est maintenant le seul gros trou fonctionnel : `wglGetProcAddress`, les slots de vtable COM, Vulkan — tous demandent d'appeler une adresse obtenue à l'exécution. Or `extern "C" (…) => R` existe maintenant comme **type**. Il ne manque que la conversion `adresse → ce type` :

```axle
unsafe {
    let f = GetProcAddress(gl, "glDrawArrays") as extern "C" (u32, i32, i32) => void;
    f(GL_TRIANGLES, 0, n);
}
```

Le gros du travail est fait. C'est peut-être la plus petite quantité de compilateur pour le plus gros déblocage produit.

---

## 2. Verbosité quotidienne — le vrai sujet maintenant

### 2.1 L'inférence existe mais personne ne s'en sert : 3 102 contre 452
```
let x : T = …   3102
let x     = …    452
```
87 % des `let` sont annotés. Et dans le *même fichier* :
```axle
let platform = new Platform()?;           // smalt README
let pool : Pool = new Pool();             // netaudit/main.axle
let platform : Platform = new Platform()?; // voxel/main.axle
```

Trois styles pour la même chose. Deux hypothèses, et il faut trancher laquelle :
- soit l'inférence marche partout et c'est de l'habitude — alors il faut un `axle fmt` / un lint qui retire l'annotation redondante, parce que 3 000 annotations c'est ~8 % du code ;
- soit elle ne marche que dans certains contextes (retour de fonction ? `new` ? appel qualifié ?) et il faut la généraliser.

Dans les deux cas, c'est le gisement de verbosité n°1 et il est déjà à moitié creusé.

### 2.2 Le moins unaire ne marche toujours pas sur une expression
`-1` en littéral fonctionne (49 sites). Mais :

```axle
let dz : i32 = 0 - rad;
let fwx : f64 = 0.0 - yaw.sin();
let lastHover : i32 = 0 - 2;        // même sur un littéral, ici
notches = 0 - WHEEL_NOTCH;
self.lastMaintain = 0 - World::MAINTAIN_TICKS;
```

**78 sites** de négation écrite comme une soustraction à zéro. C'est un correctif de parser d'une heure, c'était déjà dans la review précédente, et ça reste la chose la plus visiblement étrange quand quelqu'un ouvre un fichier Axle pour la première fois.

### 2.3 Les opérateurs composés sont là mais incomplets
```
+=   124        x = x + 1        346
-=     2        arr[i] += …        0
*=     0        arr[i] = arr[i] + …  19
|=     7
```

`+=` marche sur les locales et les champs, pas sur les éléments de tableau (0 usage contre 19 formes longues). `*=`, `/=`, `%=`, `<<=`, `>>=` n'apparaissent jamais. Et 346 `x = x + 1` subsistent, dont **80 `i = i + 1`** en fin de `while`.

Deux actions : compléter la famille, l'autoriser sur les lvalues indexées, et ajouter `++`/`--` ou un `for` qui couvre les cas restants (§2.4).

### 2.4 `for` ne remplace pas `while` : 332 contre 171
Toutes les formes de `for` observées sont `for (v of 0..n)` ou `for (v of 0..x.y)`. Rien d'autre. Il manque :
- un pas (`for (i of 0..n step 2)`) ;
- la descente (`for (i of n..0)` ou `.rev()`) ;
- l'itération d'un tableau (`for (v of arr)`) et son index (`for ((i, v) of arr.enumerate())`) ;
- le `while` avec deux compteurs, qui reste la moitié des 332.

Tant que ces cas ne sont pas couverts, l'incrément manuel de §2.3 ne disparaîtra pas.

### 2.5 Toujours pas d'arguments nommés — et les signatures ont grossi
```axle
paint(screen.frame(), uif, bigf, q, dns, v, eps, groups, hosts, pool, beat, tiers, a, nowMs);
view::rebuild(v, eps, groups, hosts, pool, a.filter, a.filterLen,
              a.sortKey, a.showLocal, a.showBound, a.frozen(nowMs));
tooltip::drawTip(f, uif, v, eps, groups, hosts, pool, tiers, dns, a, nowMs, overTier, tierHover);
```

14, 11 et 13 arguments positionnels. Trois `i32` de suite, deux `bool` de suite. Le langage a déjà la syntaxe qu'il faut — `WindowDesc { title: …, w: …, h: …, resizable: true }` est exactement la bonne ergonomie, et elle est utilisée là où c'est possible. Il suffit de l'autoriser sur les appels :

```axle
paint(frame: screen.frame(), ui: uif, big: bigf, …);
drawTip(…, overTier: overTier, hover: tierHover);
```

Gain double : lisibilité et sûreté (deux `bool` adjacents s'inversent silencieusement). C'est le premier point de confort restant après l'inférence.

### 2.6 Pas de valeurs de paramètre par défaut
Corollaire de §2.5 : chaque variante d'un appel est une fonction de plus, ou un argument de plus pour tout le monde. `Material::matte` / `textured` / `glossy` répètent les mêmes six champs ; `WindowDesc` a dû devenir une struct pour éviter ça.

### 2.7 Les casts : ~1 593, soit un toutes les 18 lignes
```
as i64  576     as ptr  186
as f64  386     as f32   43
as i32  341     as u32   24     (+ u16/u8/i8/i16/u64 ≈ 37)
```

Deux causes distinctes :

**(a) Aucune coercition élargissante.** `i32 → i64` et `i32 → f64` sont sans perte et représentent l'essentiel des 962 premiers. `Mem::take((w as i64) * (h as i64) * FLOAT_BYTES)` — trois casts pour une multiplication.

**(b) `floorToInt` renvoie le mauvais type.** 200 appels, **192 suivis de `as i32`**. La méthode s'appelle « ToInt », rend un `i64`, et 96 % des appelants veulent un `i32`. C'est un nom qui ment et un défaut mal choisi. Soit `floorToI32` / `floorToI64`, soit un retour qui s'adapte au contexte.

### 2.8 Le re-cast de pointeur : le pattern le plus répété du code neuf
```axle
let st : ptr<WinProcState> = self.mem.at() as ptr<WinProcState>;
```
**100 occurrences**, dont 21 dans un seul fichier et 11 dans une seule classe (`WinProcBlock`, où *chacune* des dix méthodes rouvre un `unsafe` et refait cette ligne).

La cause : un champ ne peut pas être typé `ptr<T>`, donc on stocke un `Blob` / un `i64` et on re-type à chaque accès. Deux correctifs possibles :
- autoriser `ptr<T>` comme type de champ (avec la contrainte de durée de vie qui va bien) ;
- ou `Blob<T>` générique, dont `at()` rend déjà `ptr<T>` (revient à §1.2).

Accessoirement `(*st).field` : ni `st.field` (auto-déréférencement) ni `st->field`. Trois caractères de bruit sur chacune des ~200 lignes concernées.

### 2.9 Les imports : 1 052 lignes, aucune importation globale
```
lignes use :        1052
avec accolades :     523
alias `as` :           5
glob `::*` :           0
```
La plus longue fait **278 caractères** :
```axle
use crate::video::win_const::{QS_ALLINPUT, WAIT_TIMEOUT, PM_REMOVE, WHEEL_DELTA, WM_CHAR,
    WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, …};
```
et celle de `netaudit/ui/tree.axle` importe **27 constantes de thème** sur une ligne.

Deux symptômes qui en découlent :
- **Les constantes se font passer pour des classes.** voxel écrit `class World { static CHUNK_SIZE : i32 = 16; static SPAN : i32 = 17; … }` — une classe sans instance, uniquement pour n'avoir à importer qu'un nom. netaudit fait le choix inverse (consts de module) et paie la ligne de 206 caractères. **Deux contournements différents pour la même feature manquante.**
- Les doublons passent en silence : `use crate::model::pulse;` deux fois dans `netaudit/main.axle`, et le même défaut dans `ui/detail.axle` et `ui/tooltip.axle`. Un `use` dupliqué ou inutilisé doit être un warning.

Il faut : `use crate::theme::*;`, un accès qualifié par module (`use crate::theme; theme::C_CARD`), et un prélude par crate.

### 2.10 `if` n'est pas une expression, et il n'y a pas de ternaire
Zéro `let x = if …`, zéro `? :`. Le code contourne avec `match` sur un booléen :
```axle
tiers.dns = match dns.ok {
    true => TierState::On,
    false => TierState::Off,
};
```
5 fois. Et ailleurs, la version longue :
```axle
let ns : i32 = player.selected;
if (wy > 0) { ns = ns - 1; } else { ns = ns + 1; }
```
`match` est déjà une expression — que `if` ne le soit pas est une asymétrie gratuite. C'est aussi la seule raison pour laquelle `let` reste souvent séparé de son initialisation, ce qui empêche l'inférence de §2.1.

### 2.11 `: void` et `return` obligatoires
721 `: void`. Et aucune forme corps-expression : `fn ok(self) : bool { return !Raw::isNil(self.base); }`. Deux ajouts triviaux (`: void` optionnel, `fn f() => expr`) qui supprimeraient plusieurs centaines de lignes — le code est plein de getters et de délégations d'une ligne.

---

## 3. Incohérences de syntaxe

### 3.1 Les champs de classe acceptent `,` **et** `;`
```axle
class Pool : Closeable {
    bytes : BytePool = new BytePool(POOL_CAP),      // virgule
    stage : i64 = Mem::take(STAGE_BYTES),
```
```axle
class WinProcBlock : Closeable {
    mem : Blob = new Blob(sizeof<WinProcState>());  // point-virgule
```
Les deux compilent, dans le même projet. Six fichiers mélangent les deux. Il faut en choisir un et rejeter l'autre — `;` pour rester cohérent avec les `struct` et les `extern "C" struct`.

### 3.2 `class X : Y` ne dit pas si Y est une classe de base ou un trait
```axle
class Chicken : Mob { … }                                  // héritage
class ChunkManager : VoxelQuery, VoxelEdit, LightSample { } // traits
class Creeper : Mob, Hostile { … }                          // les deux, mélangés
class Entity : Damageable, Physics { … }                    // traits
```
On ne peut pas savoir, en lisant une déclaration, si `Mob` est un parent dont on hérite l'état ou un contrat qu'on implémente. Java/C# séparent (`extends` / `implements`), Rust aussi (`impl Trait for`). Ici les deux passent par le même `:`. Sur un projet de 83 fichiers avec 64 traits et 53 classes dérivées, c'est un coût de lecture réel.

### 3.3 Quatre niveaux de visibilité, et un `pub(crate)` omniprésent
```
pub(crate)  1051
pub          973
pub(file)    123
```
`pub(crate)` est écrit une fois toutes les 27 lignes de code. Deux questions :
- **le défaut est-il le bon ?** Si un module doit annoter 1 051 fois qu'il est visible dans son propre crate, le défaut devrait peut-être être `pub(crate)` et le mot-clé réservé à `pub` (export) et `priv` ;
- `pub(file)` — quatre niveaux dont un qui n'existe nulle part ailleurs. Est-ce que `pub(file)` et l'absence d'annotation ne sont pas la même chose ? Si oui, il y en a un de trop.

### 3.4 Les ponctuations restent mélangées
`if (…)`, `while (…)`, `for (x of …)` parenthésés (style C/TS) mais `match x { }` sans (style Rust). Et `for (x of …)` : `of` est le mot-clé JS pour l'itération de valeurs, mais JS ne met pas de parenthèses autour d'un range et Rust utilise `in`. C'est un troisième dialecte. À trancher une fois — ce genre de détail décide de l'impression que fait le langage à la première lecture.

### 3.5 `println` vs `Console::println`
```
println(…)           109
Console::println(…)   54
```
Les deux existent et sont utilisés dans le même projet. Un des deux doit partir (garder `println` libre, comme `panic`).

### 3.6 `bool` n'a pas d'ABI dans un `extern "C" struct`
`WinProcState` déclare neuf champs `i32` là où huit sont des booléens, avec ce commentaire :

> *« `i32` rather than `bool` throughout: this record is addressed from two sides and a one-byte field would leave the neighbours' offsets depending on how each side rounds »*

Donc `bool` n'a pas de largeur définie dans un record C. C'est un manque à combler : soit `bool` vaut 1 octet dans un `extern "C" struct` (comme C++), soit il y a un `c_bool`/`BOOL32`. Sinon chaque record C forcera cette dégradation.

### 3.7 `unsafe` ne compose pas
`unsafe` est par fonction (E0707) — bon principe. Mais dans `WinProcBlock`, dix méthodes ouvrent chacune leur bloc `unsafe` pour faire exactement la même chose. Il manque un `unsafe fn` (ou `unsafe class`) qui pose le contexte une fois. 188 blocs `unsafe` dans les trois projets, dont beaucoup sont un `unsafe` par accesseur d'une ligne.

---

## 4. Nommage et stdlib

### 4.1 `malloc<T>(n)` — toujours là
74 `malloc<i32>`, 32 `malloc<i64>`, 13 `malloc<i8>`, 8 `malloc<f64>`. Ça rend un tableau borné, vérifié, libéré par le destructeur. Ça n'a rien d'un `malloc`, et ça entre en collision avec `libc_malloc` et avec `Mem::take` qui, eux, sont de la vraie mémoire brute. Trois choses différentes, deux qui portent presque le même nom. `Array::of<T>(n)` ou `new T[n]`.

### 4.2 `Mem` / `Raw` / `Blob` : trois APIs mémoire, frontière floue
- `Raw` — pointeurs `ptr`, interne à smalt ;
- `Blob` — bloc possédé, `Closeable`, adressé par offset ;
- `Mem` — adresse `i64` publique, non vérifiée, avec deux familles d'accesseurs (`…At` par octet, `…Of` par élément).

`Mem::realOf` : « real » pour `f64`. Pourquoi pas `f64Of` ? Ailleurs c'est `wordAt` (i32), `qwordAt` (i64), `dwordAt`, `udwordAt`, `wordBeAt`, `tailBits`. Ce vocabulaire vient de Win32, il est appris une fois par personne et jamais deviné. Si la largeur est dans le nom, autant que ce soit la largeur d'Axle : `i32Of`, `i64Of`, `f64Of`, `u16Of`.

Et `kmath/narrow.axle` dans voxel ajoute `halfOf` / `floatOf` / `putFloatOf` parce que `Mem` ne couvre pas `u16` et `f32` — quatrième API mémoire, dans le projet utilisateur. C'est le symptôme de §1.2.

### 4.3 `math::` en module, mais `.sin()` en méthode
```
.floorToInt()  200     math::atan2   4
.sin()          44     math::pi()    2
.sqrt()         32
.min() .max()   62
```
Deux emplacements pour la même bibliothèque. `math::pi()` reste une **fonction** alors que `pub const` traverse maintenant les crates et que `World::CHUNK_SIZE` existe — ça devrait être `math::PI` ou `f64::PI`. Et `atan2` en module pendant que `pow` est une méthode, c'est arbitraire.

### 4.4 `static` pour une constante de classe
```axle
class World {
    static CHUNK_SIZE : i32 = 16;
    static TICK_HZ : i32 = 60;
}
```
`static` en Java/C# veut dire « lié au type, mutable », et ici c'est une constante. Le mot juste est `const`. Comme `static fn` existe aussi pour les méthodes, `static` porte déjà deux sens.

### 4.5 `E0720` — un initialiseur global doit être un littéral
Documenté dans `render/text.axle` : les tables de glyphes sont des **fonctions qui renvoient un tableau** parce qu'un `const` global ne peut pas être calculé. Il manque des `const fn` / une évaluation à la compilation. Sinon chaque table est une allocation à l'exécution qu'il faut penser à ne faire qu'une fois — ce que le commentaire explique explicitement.

---

## 5. Ce qui est overkill / à retirer

| Élément | Raison |
|---|---|
| `>>>` | 13 sites restants. Les unsigned existent maintenant : `>>` sur un `u32` suffit. Deux opérateurs pour une opération. |
| `pub(file)` | 123 sites, et probablement équivalent au défaut. Quatre niveaux de visibilité pour un langage de ce périmètre, c'est un de trop. |
| `: void` | 721 sites, déductible. |
| `Console::println` | doublon de `println`. |
| Le `,` pour les champs de classe | doublon du `;`. |
| `class X { static … }` comme namespace | pas un défaut du langage, mais la preuve qu'il manque un vrai namespace de constantes ou un import global. |

---

## 6. Performance — la promesse et la mesure

Le README de voxel dit : *« Do not leave off `-O 3` … For a software rasteriser that is a fifth of the frame rate — 51 fps against 60 »*. Autrement dit, **le défaut `-O 1` coûte 18 % de perf** et il faut le savoir. Si `-O 1` ne fait rien d'utile pour ce type de code, le défaut est mal choisi, ou `-O 1` devrait dire qu'il ne fait rien.

Plus important, §1.4 : les tableaux sont contournés au lieu d'être optimisés. Ce qui manque, par ordre de rentabilité :
1. élimination du bounds-check quand la borne est prouvée par un `for (i of 0..arr.len)` ;
2. `@nobounds` / `getUnchecked` pour le reste ;
3. `@inline` / `@noinline` (aucun attribut de perf n'apparaît dans 28 605 lignes) ;
4. une garantie écrite sur le passage des petites `struct` en registres — `Vec3` est passé par valeur des millions de fois par frame ;
5. des types SIMD, pour un rasteriseur logiciel qui est le vaisseau amiral du langage.

---

## 7. Ce qui est bien et qu'il ne faut pas casser

- **`Closeable` + E0511.** Refuser à la compilation un chemin qui laisse tomber une ressource sans la fermer, c'est la meilleure idée du langage. Combiné à `defer`, ça couvre les six sorties de `Bmp::read` sans RAII et sans GC.
- **`extern "C" struct` + `sizeof<T>()`.** Le passage de la table d'offsets à la déclaration a supprimé ~270 lignes et une classe entière de bugs silencieux. Et le fichier `win32_layout_check` qui vérifie les nouveaux offsets contre les anciens est la bonne façon de faire une migration.
- **E0748 — une fonction qui lève ne peut pas franchir la frontière C.** Refuser le déroulement de pile à travers une frame `user32`, c'est un cas que la plupart des langages laissent au programmeur.
- **Le système de ports dans `axle.toml`.** Une condition, des répertoires, exactement un port actif, et un refus quand deux conditions se chevauchent sans que l'une soit plus étroite. C'est nettement plus lisible que `#[cfg]` en cascade, et le fait que `axle ports` imprime la table des seams est exactement le bon outillage. À garder tel quel.
- **`match` comme expression**, avec discriminants implicites (`enum Tile : i32 { Empty, Ground, … }`) et alternatives `A | B =>`. La meilleure syntaxe du langage.
- **`spawn` / `Task<T>` / `.isAlive()` / `.join()`.** Simple, lisible, sans runtime visible. `let body = jobs[0].join();` fait ce qu'on croit.
- **`fn f() : T ! E` + `?` + `catch e : T`.** Le contrat d'erreur est dans le type, l'échec est levé là où il se produit, et il n'y a plus de `SDL_GetError` global à relire. Le constructeur qui peut échouer a supprimé tous les objets zombies de la version précédente.
- **L'interpolation de chaîne.** 168 sites contre 6 concaténations : adoptée immédiatement, ce qui est le signe qu'elle manquait.

---

## 8. Top 10 par ratio impact / effort

| # | Changement | Effort | Gain mesuré sur ces 28 605 lignes |
|---|---|---|---|
| 1 | Moins unaire sur une expression | trivial | 78 sites absurdes |
| 2 | `: void` optionnel + corps-expression `fn f() => e` | faible | ~700 lignes |
| 3 | Coercitions élargissantes implicites | moyen | ~900 casts sur 1 593 |
| 4 | `floorToInt` rend un `i32` (ou `floorToI32`) | trivial | 192 casts |
| 5 | Arguments nommés à l'appel | moyen | tue les signatures à 14 paramètres |
| 6 | `use ::*`, accès qualifié par module, warning sur doublon | faible | ~400 lignes d'import + 3 bugs latents |
| 7 | `if` comme expression | faible | supprime le `match` sur booléen et rend l'inférence utilisable |
| 8 | Compléter `+=` (lvalues indexées, `*=`, `<<=`) + `for` avec pas/reverse/itération | moyen | 346 incréments manuels, 160 `while` |
| 9 | `getUnchecked` / `@nobounds` + élimination du check prouvable | élevé | ramène `Mem::…Of` (≈400 sites d'adresses `i64` nues) dans le langage |
| 10 | Génériques utilisateur + `dyn T` stockable en champ (E0709) | élevé | débloque la stdlib et l'architecture à seams |

Les points 1 à 7 sont tous du parsing ou de la résolution de noms. Ensemble, ils retireraient de l'ordre de **2 000 lignes sur 28 605** — 7 % — sans toucher à la sémantique.

---

## 9. Questions ouvertes

1. **L'inférence de `let` marche-t-elle partout ?** 87 % du code l'ignore, y compris sur des lignes où elle marche visiblement ailleurs. Si c'est de l'habitude, un `axle fmt` réglerait le sujet en une passe. Si c'est une limite, laquelle ?
2. **Les closures existent-elles ?** Zéro dans 28 605 lignes. Sans elles, pas de `map`/`filter`/`sort(by:)`.
3. **Le `match` est-il exhaustif sur un enum ?** Et supporte-t-il les gardes (`X if cond =>`) ? Deux occurrences seulement, ce qui laisse penser que non.
4. **Le shadowing est-il autorisé ?** (`let w = clamp(w, …)`)
5. **`pub(file)` et le défaut sont-ils différents ?** Si non, c'est un mot-clé à retirer.
6. **Un enum à payload peut-il en contenir un autre ?** Le README de smalt dit non, ce qui laisse `Event` en struct plate à 13 champs. C'est la dernière chose qui sépare Axle d'un vrai système de types algébriques.
7. **Pourquoi `-O 1` par défaut**, si c'est 18 % de perte sur le programme vitrine ?
