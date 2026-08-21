# Review du langage Axle — vue depuis sdl3-axle

Base : 42 fichiers, 5 653 lignes dont **3 341 lignes de code réel** (hors commentaires/vides).
Objectif de la review : confort du dev, verbosité, cohérence. Pas la lib.

---

## Métriques qui font mal

| Mesure | Valeur | Commentaire |
|---|---|---|
| `let x : T = ...` annotés | **276** | ~8 % des lignes de code, dont ~95 % inférables |
| Casts `as` | **171** | 1 toutes les 20 lignes de code |
| Lignes `use crate::` | **230** | **6,8 %** du code réel n'est que de l'import |
| `0.0 - x` (négation manuelle) | **50** | opérateur unaire absent |
| `x = x + 1` / `self.x = self.x + …` | **26** | opérateurs composés absents |
| `static fn` | **133 / 360 fn** | 37 % des fonctions sont dans des classes-namespace vides |
| Contournement du layout C (`blob` + `layout`) | **271 lignes** | pur coût d'absence de `repr(C)` |

Autrement dit : environ **un quart du code de cette lib n'exprime rien du domaine**. C'est le chiffre à faire baisser.

---

## 1. Bloqueurs structurels (impossible à contourner proprement)

### 1.1 Pas de pointeur de fonction compatible C — le plus gros manque
`win_class.axle` documente le trou : une fonction Axle est un couple gras `{code, env}`, donc impossible de fournir un `WNDPROC`. Conséquences en cascade dans cette lib seule :

- pas de window procedure → le jeu **freeze pendant le redimensionnement** (limitation assumée dans le README, mais c'est une régression fonctionnelle visible par l'utilisateur final) ;
- `WM_SIZE`/`WM_SETFOCUS`/`WM_CLOSE` reconstruits par polling → tout `core/pump.axle` est un contournement ;
- pas de threads (`CreateThread`) ;
- pas de `EnumDisplayMonitors` → un seul écran ;
- **pas de GPU du tout** : OpenGL > 1.1, D3D11/12 et Vulkan exigent tous d'appeler une adresse obtenue à l'exécution.

Ce dernier point est le plus grave : ça veut dire qu'aucun jeu sérieux ne peut être écrit en Axle aujourd'hui. Il faut deux choses :

```axle
// 1. une fonction sans capture peut se dégrader en pointeur nu
extern "C" fn wndProc(hwnd: ptr, msg: u32, wp: usize, lp: isize) : isize { ... }

// 2. un type appelable, et l'appel d'une adresse runtime
type WndProc = extern fn(ptr, u32, usize, isize) -> isize;
unsafe {
    let f : WndProc = GetProcAddress(m, "glDrawArrays") as WndProc;
    f(...);
}
```

C'est le déblocage n°1. Sans lui, Axle reste un langage avec lequel on ne peut pas parler au monde réel.

### 1.2 Pas de `repr(C)` — 271 lignes de taxe
> *"the compiler permutes struct fields to close padding holes and offers no `repr(C)`, so an Axle `struct` cannot describe a `MSG`"* — `kernel/raw.axle`

Résultat : `MSG`, `WNDCLASSEXW`, `RECT`, `POINT`, `BITMAPINFO` sont des `Blob` + une table d'offsets numériques écrits à la main, avec ce commentaire terrifiant dans `layout.axle` : *"a wrong number is a silent memory corruption rather than a compile error"*.

Le dev écrit :
```axle
wc.setDword(WC_CB_SIZE, WC_BYTES as i32);
wc.setHandle(WC_WNDPROC, proc);
```
au lieu de :
```axle
let wc = WNDCLASSEXW { cbSize: sizeof<WNDCLASSEXW>(), lpfnWndProc: proc, ... };
```

Il faut : `@repr(C)`, `@packed`, `@align(n)`, `sizeof<T>()`, `offsetof(T, field)`. La permutation de champs est une bonne optimisation par défaut — il faut juste pouvoir la désactiver.

### 1.3 Pas de types non signés
Pas de `u8`/`u16`/`u32`/`u64`/`usize`. Conséquences visibles :

- `Raw::u16At` **reconstruit un mot 16 bits octet par octet** pour éviter l'extension de signe. Deux lectures mémoire au lieu d'une, dans une lib qui vend la performance ;
- `>>>` (l'opérateur JS) existe uniquement pour compenser ;
- `WinPump::signedWord` réimplémente à la main l'extraction d'un `WORD` ;
- `color.axle` ne peut pas stocker l'alpha : *"a colour with the alpha bit set would be a negative i32"* ;
- `KeyboardState` stocke des booléens en `i8[]` avec `1 as i8` / `!= (0 as i8)`.

Pour un langage bas niveau c'est une amputation. Ajouter les unsigned permettrait ensuite de **supprimer `>>>`** (deux opérateurs pour une opération = dette).

### 1.4 La division qui trap
Documentée quatre fois dans la lib comme un piège (`vec`, `mat`, `quat`, `timer`, `raster`). Elle force des gardes epsilon partout :

```axle
if (len < VEC_EPSILON) { return Vec3::zero(); }
if (hz <= 0) { self.freq = CLOCK_US_PER_SEC; }
```

Pour l'entier c'est défendable. **Pour le flottant c'est un choix hostile et non standard** : IEEE-754 définit `1.0/0.0 = +inf` et `0.0/0.0 = NaN`, tous les codes graphiques du monde comptent dessus, et le trap transforme un pixel bizarre en crash du jeu. Proposition : flottants conformes IEEE, entiers avec `a /? b` (renvoie `T?`) ou `a.divOr(b, fallback)` pour la version sûre, et trap seulement en mode debug.

### 1.5 Constructeurs sans canal d'échec
> *"Construction cannot fail in Axle (a constructor has no failure channel)"* — `core/init.axle`

D'où le pattern `new X(); if (!x.ok())` répété partout, et **des objets zombies inventés type par type** : `Blob(0)` mort, `Texture` magenta, `Event::none()`, `Vec3::zero()` quand la normalisation échoue, `Window` avec un `hwnd` nul. Chaque type doit réinventer son état invalide, et rien n'empêche de l'utiliser.

### 1.6 Pas d'`Option`/nullable, pas de `Result`
Les deux commentaires les plus révélateurs de la lib :

> *"a nullable class would force every caller through a narrowing dance"* — `video/window.axle`
> *"those signal failure by throwing, and every caller would then have to carry an `! IOException` contract up to `main`"* — `io/file.axle`

Le premier dit que le nullable n'existe pas ou n'est pas confortable ; le second dit que le mécanisme d'erreur existant (exceptions checked) est **si pénible que la lib le contourne délibérément**. Deux signaux forts.

TypeScript règle ça avec `T | null` + narrowing par flux (`if (x !== null)`), Rust avec `Option`/`Result` + `?`. Il faut au moins l'un des deux. Sans ça, chaque API invente sa convention et le compilateur ne vérifie rien.

### 1.7 Pas d'union / enum à payload complet
`core/event.axle` : *"Axle has no union, and a tagged enum payload cannot yet carry every shape needed here"* → l'`Event` est aplati en **13 champs** dont la validité dépend d'un `kind`, documentée dans un tableau markdown. C'est du C des années 90.

L'enum à payload est **la** feature qui rend Rust et TS agréables. Priorité haute :
```axle
enum Event {
    KeyDown { scancode: Scancode, repeat: bool },
    Resized { width: i32, height: i32 },
    Quit,
}
match e {
    Event::Resized { width, height } => device.resize(width, height),
    _ => {}
}
```

### 1.8 Un trait ne peut pas être un type de champ
> *"The trait is used at parameter positions, never as a field type"* — `render/device.axle`

Donc on ne peut pas stocker un backend, écrire un système de plugins, ou une liste hétérogène. Il manque les trait objects (`dyn RenderDevice` / `box<RenderDevice>`).

---

## 2. Verbosité quotidienne — le ratio impact/effort le meilleur

### 2.1 Inférence de type sur `let` (276 sites)
```axle
let cube : Mesh = Primitives::cube(1.6);      // aujourd'hui
let cube = Primitives::cube(1.6);             // attendu
```
C'est le point n°1 pour « aussi agréable que du TS ». TS lui-même n'annote que ce qui est ambigu. Garder l'annotation possible (elle documente), la rendre optionnelle.

### 2.2 Négation unaire absente (50 sites)
```axle
Vec3::make(0.0 - 0.4, 0.0 - 1.0, 0.0 - 0.35)   // aujourd'hui, illisible
Vec3::make(-0.4, -1.0, -0.35)                   // attendu
```
Correctif de parser d'une heure. À faire aujourd'hui.

### 2.3 Complément binaire `~` absent
`mouse.axle` justifie sur cinq lignes pourquoi il écrit `x ^ (x & m)` au lieu de `x & ~m`. Même remarque.

### 2.4 Opérateurs composés absents (26 sites)
`+= -= *= /= %= &= |= ^= <<= >>=`. `++`/`--` optionnels (source de bugs), mais `+=` est non négociable.

### 2.5 Coercitions élargissantes + index de tableau (171 casts)
Le pire exemple, dans le chemin chaud du rasteriseur :
```axle
self.texels[(y as i64) * (self.w as i64) + (x as i64)] = packed;
```
Trois casts sans perte pour une ligne. Deux correctifs :
- **coercition implicite quand elle est sans perte** : `i32 → i64`, `i32 → f64`, `f32 → f64` ;
- **l'indexation accepte n'importe quel entier** (le compilateur promeut).

À lui seul, ce point supprime plus de 100 casts sur 171. Le cast reste obligatoire là où il compte : rétrécissement, flottant → entier, `ptr`.

### 2.6 Littéraux non inférés vers le type cible
```axle
self.down[idx] = 1 as i8;
return self.down[idx] != (0 as i8);
```
Un littéral entier doit prendre le type du contexte. `0` et `1` suffisent.

### 2.7 Imports : 6,8 % du code
`win_pump.axle` : **33 lignes de `use`** avant la première ligne utile, dont 20 juste pour des constantes `WM_*` du même module. Il manque :
```axle
use crate::video::windows::win_const::{WM_CHAR, WM_CLOSE, WM_KEYDOWN};  // groupé
use crate::video::windows::win_const::*;                                // glob
use crate::core::event;  puis  event::Event                             // par module
use crate::math::vec::Vec3 as V3;                                       // alias
pub use crate::core::init::Sdl;                                         // re-export
```

**Incohérence notable** : depuis l'extérieur c'est `use sdl3::Sdl` (plat), en interne `use crate::core::init::Sdl` (profond). Il y a donc un aplatissement automatique à la frontière du crate qui n'existe pas à l'intérieur. Soit on le généralise, soit on le rend explicite via `pub use` — mais pas les deux régimes.

### 2.8 `lib.axle` : 63 lignes de câblage manuel
Lister chaque module à la main pour qu'il entre dans l'unité de compilation, c'est du Makefile déguisé. Un fichier ajouté et oublié disparaît silencieusement. L'arborescence sur disque **est** l'arborescence de modules — que le compilateur la découvre (Go, Zig moderne).

### 2.9 Struct literals : tous les champs obligatoires, aucun raccourci
```axle
return Vec3 { x: x, y: y, z: z };                    // 100 % redondant
return Mat4 { m00: m00, m01: m01, /* … 16 fois … */ };
```
Il manque trois choses qui vont ensemble :
- **field-init shorthand** : `Vec3 { x, y, z }` ;
- **valeurs par défaut de champ** + **spread** : `Event { kind, timestamp, ..Event::none() }` ;
- ce qui supprimerait `Event::make` (13 champs), et fusionnerait `Material::matte`/`textured`/`glossy` qui répètent chacune les 6 mêmes champs.

### 2.10 Pas d'arguments nommés
La lib se plaint elle-même dans `shade.axle` : *"six positional arguments of the same type is how a light and an eye end up swapped"*. Et `ClipVertex::make` prend **12 `f64` positionnels**. `Texture::checker(128, 8, a, b)` — 128 quoi ? 8 quoi ?

```axle
Texture::checker(size: 128, cells: 8, a: orange, b: brown);
```
Gain double : lisibilité **et** sûreté, à coût de compilation nul.

### 2.11 Paramètres non réassignables
Pattern répété dans `Texture`, `Mesh`, `Primitives::sphere`, `Display::suggestedSize`, `Camera` :
```axle
let cw : i32 = w;              // copie uniquement pour pouvoir clamper
if (cw < 1) { cw = 1; }
```
Autoriser `fn f(mut w : i32)`, ou le shadowing (`let w = clamp(w, 1, max)`). Idéalement les deux.

### 2.12 Pas de destructuring de tuple
Les tuples existent (`(i32, i32)` en retour de `WinWindow::clientSize`), mais :
```axle
let size : (i32, i32) = WinWindow::clientSize(self.hwnd);
let nw : i32 = size.0;
let nh : i32 = size.1;
```
trois lignes pour `let (nw, nh) = WinWindow::clientSize(self.hwnd);`. Le déstructuring manque aussi dans les `let` de struct et les paramètres.

### 2.13 `: void` et `return` obligatoires
```axle
fn ok(self) : bool { return !Raw::isNil(self.base); }   // aujourd'hui
fn ok(self) => !Raw::isNil(self.base);                   // corps-expression
fn dispose(mut self) { ... }                             // void implicite
```
La lib est saturée de méthodes d'une ligne (getters, délégations). Un corps-expression y supprimerait plusieurs centaines de lignes.

### 2.14 Getters manuels partout
`fn width(self) : i32 { return self.w; }` — répété dans `Window`, `Texture`, `RenderTarget`, `Mesh`, `Camera`, `Events` (qui n'est **que** de la délégation : `mouseX`, `mouseY`, `mouseDX`, `mouseDY`, `mouseWheel`, `isKeyDown`, `isButtonDown`…).

Les `struct` ont `pub x : f64` mais pas les `class`. Autoriser `pub` sur les champs de classe, ou des propriétés (`get width => self.w`), ou de la délégation déclarative.

### 2.15 Pas d'interpolation de chaîne, pas de méthodes sur primitives
```axle
win.setTitle("sdl3-axle — cube — " + I64::toString(frames) + " fps");
// attendu :
win.setTitle("sdl3-axle — cube — ${frames} fps");
```
`I64::toString(x)` au lieu de `x.toString()` : les primitives n'ont pas de méthodes. Pour un langage qui vise le confort TS, les template literals sont un must.

### 2.16 Pas de `defer`
Sans RAII sur `ptr`, tout `Blob` se ferme à la main, et chaque chemin de sortie anticipée doit le refaire (`WinClass::defaultProc`, `WinRelative::recentre`, `AssetFile::readAll`). C'est exactement le problème que `defer` résout :
```axle
let dll = Wide::from(WIN_USER32_DLL);
defer dll.dispose();
```

---

## 3. Cohérences cassées

### 3.1 Ponctuation mixte
`if (...)`, `while (...)`, `for (x of ...)` avec parenthèses (style C/TS) mais `match x { ... }` sans (style Rust). Choisir un camp. Le mélange se remarque à chaque fichier.

### 3.2 `for (x of a..b)` — le `of` est un faux ami
En JS, `for...of` itère des valeurs et `for...in` des clés ; en Rust c'est `in`. Ici c'est `of` **avec** parenthèses : un troisième dialecte. Et le `for` reste minoritaire (5 usages contre 15 `while`), visiblement parce qu'il ne couvre pas les cas à deux compteurs, à pas variable ou en `i64`. Un `for` qui ne remplace pas le `while` dans les deux tiers des cas n'a pas fait son travail.

### 3.3 `Self` manquant
```axle
static fn u16At(base : ptr, off : i64) : i32 {
    return Raw::u8At(base, off) | (Raw::u8At(base, off + 1) << 8);  // dans la classe Raw
}
```
Se renommer soi-même à l'intérieur de son propre type. Idem `MouseState::maskOf` appelé depuis `MouseState`, `Raster::clampInt` depuis `Raster`. Il faut `Self::`, ou mieux : résolution implicite dans la portée du type.

### 3.4 Ordre de déclaration significatif = bug
> *"A static method must be declared before it is called, within the same class. A forward reference resolves against the wrong signature and reports E0006 Wrong number of arguments: expected N, found N+1 — the compiler prepends a `self`"*

Ce n'est pas une règle de langage, c'est un bug de résolution de noms **avec un message d'erreur qui pointe ailleurs que la cause**. Le README avoue que « plusieurs blocs de la lib sont placés au-dessus de leurs appelants uniquement pour ça ». À corriger par une passe de collecte des signatures avant typage. Coût du bug pour le dev : élevé, car le message ment.

### 3.5 `pub const` ne traverse pas les crates (E0035)
Conséquences directes dans le code :
- `WindowFlags` devient une classe de 4 méthodes statiques qui retournent des constantes ;
- `Math::pi()` est une **fonction** au lieu d'une constante.

Une constante publique qui ne s'exporte pas, c'est un bug pur. Il déforme le style de toute la lib.

### 3.6 `own` exigé sur des valeurs copiables (E0513)
```axle
fn push(mut self, own e : Event) : void
fn setVertex(mut self, i : i32, own v : Vertex) : void
fn setLight(mut self, own light : DirectionalLight) : void
```
`Event`, `Vertex`, `DirectionalLight` sont des `struct` = des valeurs, copiées de toute façon. Exiger `own` ici est du bruit sans contrepartie sémantique. `own` devrait ne concerner que les types porteurs de ressource.

### 3.7 `mut` sur paramètre-classe rejeté (E0281)
> *"`mut` on a class parameter is rejected as never-mutated — calling a mutating method through it is not a mutation of the binding"*

Techniquement exact, pédagogiquement désastreux : le dev voit « paramètre jamais muté » alors qu'il vient d'appeler `.resize()` dessus. La distinction mutation-du-binding / mutation-de-la-valeur doit être invisible sauf si elle sert à quelque chose. Idem côté locales : `let` est réassignable (`resized.width = …` dans `pump.axle`) mais `self` a besoin de `mut` — deux régimes de mutabilité dans le même langage.

### 3.8 `malloc<T>(n)` / `free(x)` — nommage à jeter
`malloc<Event>(256)` renvoie un **tableau borné, vérifié, libéré par le destructeur synthétisé**. Ça n'a rien d'un `malloc`. Le nom fait croire à de la mémoire brute et entre en collision directe avec `libc_malloc` (qui, lui, est le vrai). Et `free(self.color)` dans `RenderTarget::resize` contredit frontalement « reclaimed by the synthesised destructor ».

Proposer : `Array::zeroed<T>(n)`, `new i32[n]`, ou `[i32; n]`. Réserver `malloc`/`free` au module libc.

### 3.9 La règle de libération n'est pas apprenable
`render/soft/target.axle` consacre **quinze lignes de commentaire** à expliquer pourquoi `color` doit être libéré à la main et pas `depth` : parce que `pixels()` fait fuiter un alias de `color`, ce qui disqualifie le champ *à l'échelle du programme*.

Le raisonnement est juste et la prudence du compilateur est la bonne. Mais c'est **non déductible localement** : rien à la déclaration de `color` ne le signale. Il faut a minima :
- un diagnostic proactif : « ce champ ne sera pas récupéré automatiquement car il est aliasé par `pixels()` (ligne N) » ;
- un marqueur explicite dans le code (`@manual color : i32[];`) ;
- et un `destructor { }` utilisateur, absent aujourd'hui, qui rendrait `dispose()` inutile.

### 3.10 Le modèle `unsafe` est percé
`unsafe` non propagatif (E0707), confiné à un fichier : l'idée est excellente et l'audit `grep unsafe` fonctionne. **Mais** :
- `Raw::at(a : i64) : ptr` est une fonction **safe** qui fabrique un pointeur depuis n'importe quel entier ;
- les `native fn` (FFI) sont appelables **sans `unsafe`** — `CreateWindowExW`, `libc_free`, `StretchDIBits` sont invoquées depuis du code safe.

Donc n'importe qui peut fabriquer un pointeur arbitraire et le passer à `libc_free` sans écrire `unsafe` une seule fois. Le confinement est cosmétique. Correctif : **tout appel `native fn` est unsafe**, et les fonctions qui produisent un `ptr` depuis un entier le sont aussi.

### 3.11 Nommage stdlib : trois conventions dans un même module
```
Math::sqrt / sin / cos / pow / tan / acos / atan2     — pas de suffixe
Math::minF64 / maxF64 / absF64                        — suffixe de type
Math::floorToInt / ceilToInt                          — suffixe de retour… mais "Int" = i64
Math::pi()                                            — constante déguisée en fonction
```
Et donc dans le code : `Math::floorToInt(x) as i32` — la fonction dit « Int » et il faut caster derrière. `min`/`max`/`abs` doivent être surchargés ou génériques ; `floorToInt` doit être `floorToI32`/`floorToI64` ou `x.floor()` renvoyant `f64`.

### 3.12 Nommage FFI incohérent
```
std::ffi::libc::mem::libc_malloc     — préfixé
std::ffi::libc::fs::fopen            — non préfixé
```
Même stdlib, deux conventions. Le préfixe `libc_` est de toute façon redondant avec le chemin.

### 3.13 `@link_name` redondant
```axle
@link_name("RegisterClassExW")
native fn RegisterClassExW(wc : ptr) : i32;
```
Le nom est répété dans **tous** les fichiers `sys/`. Quand le nom Axle est identique au symbole, l'attribut devrait être implicite. Et il manque un bloc :
```axle
extern "C" from "user32" {
    fn RegisterClassExW(wc: ptr) : i32;
    fn CreateWindowExW(...) : ptr;
}
```
Accessoirement : `native` vs `extern` — `extern` est le terme que tout le monde attend.

### 3.14 `s.length` (propriété) vs `s.byteAt(i)` (méthode)
Et `s.length` est un `i32` tandis que `byteAt` prend un `i64` — d'où `s.byteAt(i as i64)` avec `i : i32` issu de `s.length`. Deux incohérences empilées dans la même expression.

### 3.15 `ptr` vs `ptr<T>` : trois conversions sous un même `as`
```axle
z as ptr          // entier → pointeur
buf as ptr        // décroissance de tableau (array decay)
p as i64          // pointeur → entier
```
Trois opérations de danger très différent, un seul opérateur. Et `ptr` nu (= `void*`) coexiste avec `ptr<i32>` sans que la relation soit nommée. Suggestion : `rawptr` ou `ptr<void>`, et `buf.asPtr()` pour la décroissance de tableau (elle mérite d'être cherchable).

### 3.16 Conventions de nommage des factories
`Vec3::make`, `Mat4::rows`, `Color::rgb`, `Color::bytes`, `Wide::from`, `Texture::white`, `Quat::axisAngle`. C'est de la stdlib/lib, pas du langage — mais si Axle veut une culture cohérente, il faut trancher tôt : `from`/`of`/`make`, une seule.

---

## 4. Overkill / à supprimer

| Élément | Raison |
|---|---|
| `>>>` | n'existe que faute d'unsigned ; deux opérateurs pour une opération |
| `own` sur types valeur | bruit sans sémantique |
| `@link_name` quand le nom coïncide | répétition mécanique |
| `: void` | déductible |
| annotation de type obligatoire | déductible |
| `lib.axle` de câblage | déductible du système de fichiers |
| classes 100 % statiques | 133 `static fn` uniquement parce qu'il n'y a ni fonctions libres exportables ni namespaces |
| `new` devant les classes | le typeur sait déjà que c'est une classe |

Sur le dernier point de tableau : `Raw`, `Wide`, `WinClass`, `WinPump`, `WinRelative`, `Display`, `Primitives`, `Shader`, `Bmp`, `AssetFile`, `WindowFlags` — onze classes sans un seul champ. Ce sont des modules. Soit on autorise `pub fn` libre exportable, soit on assume un mot-clé `mod`/`namespace`.

---

## 5. Manques par rapport à la promesse « aussi agréable que TS »

Rien dans la lib n'utilise :
- **de closure ou de fonction de première classe** (alors que le README dit que la représentation `{code, env}` existe) ;
- **de générique défini par l'utilisateur** (seul `malloc<T>` est générique — un builtin) ;
- **de collection** : pas de `Vec`/`List`/`Map`. `EventQueue` réimplémente un ring buffer, `Mesh` gère ses compteurs à la main, tout est `malloc<T>(n)` + un `i32` de longueur.

Si ces trois choses existent, elles sont invisibles et donc probablement inconfortables. Si elles n'existent pas, elles sont plus importantes que tout le reste de cette review pour l'objectif « agréable comme TS ».

Manquent aussi : `arr.map/filter/forEach`, slices (`buf[a..b]`), tableaux 2D (`y * width + x` est écrit à la main **dix fois** dans `texture` + `target`), `assert`, un runner de tests (`axle test`), et un `///` en plus du `/** */` façon JSDoc.

---

## 6. Performance — le contrat n'est pas tenu

L'argument de vente est « l'optimisation totale de mon compilateur ». Or dans la boucle par pixel de `raster.axle` :

```axle
if (iw <= target.depthAt(x, y)) { continue; }   // 4 comparaisons de bornes + calcul d'index
target.shade(x, y, iw, Shader::fragment(...));  // re-teste les mêmes bornes, recalcule le même index
```

Chaque fragment paie deux fois le bounds-check et deux fois `y * width + x`. Il manque :
- une échappatoire locale : `unsafe { arr.getUnchecked(i) }` ou `@nobounds` sur un bloc ;
- `@inline` / `@noinline` ;
- une garantie que `Vec3` (struct de 3 `f64`) est bien passée en registres et non par la pile ;
- de la vectorisation ou au moins des types SIMD, pour un rasteriseur logiciel.

Sans ça, « optimisation totale » est une promesse invérifiable par le dev.

---

## 7. Ce qui est bien — à ne pas casser

- `match` **comme expression** avec `=>` : la meilleure syntaxe du langage. `Primitives::faceNormal` et `WinPump::buttonOf` sont les deux plus jolies fonctions de la lib.
- **Enums à discriminant explicite typé** (`enum Scancode : i32 { A = 4, … }`) : exactement ce qu'il faut pour la FFI, et mieux que Rust sur ce point précis.
- **`struct` = valeur / `class` = référence** : modèle mental simple, immédiatement compris. (Nuance en 3.x : rien à l'usage ne rappelle lequel on manipule.)
- **`crate::` explicite** : pas d'ambiguïté sur l'origine d'un symbole.
- **Tableaux vérifiés par défaut**, destructeur synthétisé : bon défaut.
- **Pas de global mutable** : contrainte dure, mais elle a produit un meilleur design que SDL lui-même (`Sdl` porte l'état au lieu d'un `static _this`), et le README le reconnaît.
- **Tuples en retour** : `(i32, i32)` sans cérémonie.
- **`unsafe` non propagatif** : bonne idée, à sécuriser (3.10).
- **Ranges `..` / `..=`**, propagation de `[link]` via `axle.toml` : rien à redire.

---

## 8. Top 10 par ratio impact / effort

| # | Changement | Effort | Gain sur cette lib |
|---|---|---|---|
| 1 | Inférence de `let` | faible | −276 annotations |
| 2 | `-x`, `~x`, `+=` et famille | trivial | −76 expressions absurdes |
| 3 | Coercitions élargissantes + index entier libre | moyen | −100 casts environ |
| 4 | `use {a, b}`, `*`, alias, `pub use` | faible | −150 lignes d'import |
| 5 | Field shorthand + defaults + spread | moyen | supprime `Event::make`, fusionne `Material::*` |
| 6 | Surcharge d'opérateurs sur les struct valeur | moyen | rend `math/` lisible |
| 7 | `T?` + narrowing (et/ou `Result` + `?`) | élevé | tue tous les objets zombies |
| 8 | `@repr(C)` + `sizeof`/`offsetof` | moyen | −271 lignes (`blob` + `layout`) |
| 9 | Pointeurs de fonction C-ABI + appel d'adresse runtime | élevé | débloque GPU, threads, callbacks |
| 10 | Corriger E0006 (ordre) et E0035 (`pub const`) | faible | ce sont des bugs, pas des règles |

Faire 1–4 seulement retirerait déjà **de l'ordre de 500 lignes sur 3 341**, soit 15 % du code, sans toucher à la sémantique.

---

## 9. Questions ouvertes

Ces points ne sont pas décidables depuis le code seul :

1. **Les génériques utilisateur existent-ils ?** (`fn max<T>`, `class List<T>`). Rien dans 5 831 lignes n'en définit.
2. **Les closures sont-elles utilisables** en pratique, et peut-on écrire `arr.map(x => x * 2)` ?
3. **Le `match` est-il exhaustif** sur les enums ? Supporte-t-il les alternatives `A | B =>` et les gardes `if` ? (`buttonOf` écrit deux bras identiques pour `WM_RBUTTONDOWN`/`WM_RBUTTONUP`.)
4. **Le shadowing est-il autorisé** ? Le pattern `let cw : i32 = w;` suggère que non.
5. **Pourquoi `Camera` stocke `eyeX`/`eyeY`/`eyeZ` séparément** au lieu d'un champ `Vec3` ? Limitation (struct valeur en champ de classe ?) ou choix de la lib ? Si c'est une limitation, elle est majeure et je l'ai ratée.
6. **`for` accepte-t-il `i64`, un pas, l'itération d'un tableau** ? Le ratio 5 `for` / 15 `while` laisse penser que non.
7. **Un destructeur utilisateur est-il prévu ?** C'est ce qui permettrait de supprimer les `dispose()` manuels.
