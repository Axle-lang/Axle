# Review du langage Axle — vue depuis sdl3-axle

Base : 42 fichiers, 5 653 lignes dont **3 341 lignes de code réel** (hors commentaires/vides).
Objectif de la review : confort du dev, verbosité, cohérence. Pas la lib.

---

## Métriques qui font mal

| Mesure | Valeur | Commentaire |
|---|---|---|
| Casts `as` | **171** | 1 toutes les 20 lignes de code |
| Lignes `use crate::` | **230** | **6,8 %** du code réel n'est que de l'import |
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

### 1.6 Pas de `Result`, et le canal d'erreur existant est contourné
`T | null` existe désormais (classe, `string`, valeur numérique, `struct`, `enum`), ce qui tue une partie des objets zombies. Reste le second commentaire, le plus révélateur de la lib :

> *"those signal failure by throwing, and every caller would then have to carry an `! IOException` contract up to `main`"* — `io/file.axle`

Le mécanisme d'erreur existant (exceptions checked) est **si pénible que la lib le contourne délibérément**. Il manque le pendant valeur : `Result<T, E>` + un opérateur de propagation (`?`), ou une ergonomie de contrat `!` qui ne remonte pas jusqu'à `main` à la main. Sans ça, chaque API invente sa convention pour l'échec récupérable et le compilateur ne vérifie rien.

### 1.8 Un trait ne peut pas être un type de champ (E0709)
> *"The trait is used at parameter positions, never as a field type"* — `render/device.axle`

`dyn T` marche en paramètre, en local et en élément de tableau ; en **champ** il reste E0709. Donc on ne peut pas stocker un backend, écrire un système de plugins, ou une structure qui retient son implémentation.

---

## 2. Verbosité quotidienne — le ratio impact/effort le meilleur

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
Le groupe (`use a::{b, c}`) et l'alias (`as`) existent. Manquent encore :
```axle
use crate::video::windows::win_const::*;                                // glob
use crate::core::event;  puis  event::Event                             // par module
pub use crate::core::init::Sdl;                                         // re-export
```
`win_pump.axle` : **33 lignes de `use`** avant la première ligne utile, dont 20 juste pour des constantes `WM_*` du même module — c'est le glob qui les tue.

**Incohérence notable** : depuis l'extérieur c'est `use sdl3::Sdl` (plat), en interne `use crate::core::init::Sdl` (profond). Il y a donc un aplatissement automatique à la frontière du crate qui n'existe pas à l'intérieur. Soit on le généralise, soit on le rend explicite via `pub use` — mais pas les deux régimes.

### 2.8 `lib.axle` : 63 lignes de câblage manuel
Lister chaque module à la main pour qu'il entre dans l'unité de compilation, c'est du Makefile déguisé. Un fichier ajouté et oublié disparaît silencieusement. L'arborescence sur disque **est** l'arborescence de modules — que le compilateur la découvre (Go, Zig moderne).

### 2.11 Paramètres non réassignables
Pattern répété dans `Texture`, `Mesh`, `Primitives::sphere`, `Display::suggestedSize`, `Camera` :
```axle
let cw : i32 = w;              // copie uniquement pour pouvoir clamper
if (cw < 1) { cw = 1; }
```
Autoriser `fn f(mut w : i32)` réassignable, ou le shadowing (`let w = clamp(w, 1, max)`). Idéalement les deux.

### 2.12 Pas de destructuring de tuple
Les tuples existent (`(i32, i32)` en retour de `WinWindow::clientSize`), mais :
```axle
let size : (i32, i32) = WinWindow::clientSize(self.hwnd);
let nw : i32 = size.0;
let nh : i32 = size.1;
```
trois lignes pour `let (nw, nh) = WinWindow::clientSize(self.hwnd);`. Le déstructuring manque aussi dans les `let` de struct et les paramètres — il n'existe que dans le `for`.

### 2.13 Pas de corps-expression
Le `: void` est déjà optionnel. Reste le corps :
```axle
fn ok(self) : bool { return !Raw::isNil(self.base); }   // aujourd'hui
fn ok(self) => !Raw::isNil(self.base);                   // corps-expression
```
La lib est saturée de méthodes d'une ligne (getters, délégations). Un corps-expression y supprimerait plusieurs centaines de lignes.

### 2.14 Getters manuels partout
`fn width(self) : i32 { return self.w; }` — répété dans `Window`, `Texture`, `RenderTarget`, `Mesh`, `Camera`, `Events` (qui n'est **que** de la délégation : `mouseX`, `mouseY`, `mouseDX`, `mouseDY`, `mouseWheel`, `isKeyDown`, `isButtonDown`…).

Le parser accepte une visibilité sur un champ de classe ; ce qui manque est l'étage au-dessus : des propriétés (`get width => self.w`) ou de la délégation déclarative, pour que la lecture d'un champ ne coûte pas une méthode écrite à la main.

### 2.15 Pas de méthodes sur les primitives par défaut
L'interpolation existe (`"… ${frames} fps"`, y compris en template backtick). Reste :
```axle
I64::toString(x)   // au lieu de  x.toString()
```
Le mécanisme existe pourtant — `trait … { impl Self { i32 => … } }` dispatche déjà une méthode sur un primitif. Ce qui manque, c'est que la **stdlib** l'utilise : `toString`, `abs`, `min`, `max`, `clamp` sur les types numériques.

---

## 3. Cohérences cassées

### 3.1 Ponctuation mixte
`if (...)`, `while (...)`, `for (x of ...)` avec parenthèses (style C/TS) mais `match x { ... }` sans (style Rust). Choisir un camp. Le mélange se remarque à chaque fichier.

### 3.2 `for (x of …)` — le `of` est un faux ami, et le `for` ne remplace pas le `while`
`for … of` itère maintenant un tableau autant qu'un range. Restent deux choses :

- En JS, `for...of` itère des valeurs et `for...in` des clés ; en Rust c'est `in`. Ici c'est `of` **avec** parenthèses : un troisième dialecte.
- Le `for` reste minoritaire (5 usages contre 15 `while`), parce qu'il ne couvre ni les cas à deux compteurs, ni le pas variable, ni l'itération d'une collection (`ArrayList<T>` / `HashMap<K, V>` → E0517, pas de protocole d'itérateur). Un `for` qui ne remplace pas le `while` dans les deux tiers des cas n'a pas fait son travail.

### 3.3 `Self` manquant
```axle
static fn u16At(base : ptr, off : i64) : i32 {
    return Raw::u8At(base, off) | (Raw::u8At(base, off + 1) << 8);  // dans la classe Raw
}
```
Se renommer soi-même à l'intérieur de son propre type. Idem `MouseState::maskOf` appelé depuis `MouseState`, `Raster::clampInt` depuis `Raster`. Il faut `Self::`, ou mieux : résolution implicite dans la portée du type.

### 3.5 `pub const` ne traverse pas les crates (E0035)
Conséquences directes dans le code :
- `WindowFlags` devient une classe de 4 méthodes statiques qui retournent des constantes ;
- `Math::pi()` est une **fonction** au lieu d'une constante.

Une constante publique qui ne s'exporte pas, c'est un bug pur. Il déforme le style de toute la lib.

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
- un marqueur explicite dans le code (`@manual color : i32[];`).

Le `drop { }` utilisateur existe côté langage — c'est lui qui doit rendre les `dispose()` manuels inutiles, une fois le diagnostic en place.

### 3.10 Le modèle `unsafe` est percé
`unsafe` non propagatif (E0707), confiné à un fichier : l'idée est excellente et l'audit `grep unsafe` fonctionne. **Mais** :
- `Raw::at(a : i64) : ptr` est une fonction **safe** qui fabrique un pointeur depuis n'importe quel entier ;
- les `extern "C" fn` (FFI) sont appelables **sans `unsafe`** — `CreateWindowExW`, `libc_free`, `StretchDIBits` sont invoquées depuis du code safe.

Donc n'importe qui peut fabriquer un pointeur arbitraire et le passer à `libc_free` sans écrire `unsafe` une seule fois. Le confinement est cosmétique. Correctif : **tout appel `extern "C" fn` est unsafe**, et les fonctions qui produisent un `ptr` depuis un entier le sont aussi.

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

### 3.13 Pas de bloc `extern` groupé
Chaque déclaration porte sa propre ligne `extern "C" fn`, alors qu'un fichier `sys/` en aligne quarante venant toutes de la même DLL — et la bibliothèque d'origine n'est écrite nulle part :
```axle
extern "C" from "user32" {
    fn RegisterClassExW(wc : ptr) : i32;
    fn CreateWindowExW(...) : ptr;
}
```
Le bloc dit en une ligne ce que le `[link]` de `axle.toml` répète à la main, et rapproche le nom de la bibliothèque des symboles qu'elle fournit.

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
| `>>>` | les unsigned existent : deux opérateurs pour une opération |
| `@link_name` quand le nom coïncide | répétition mécanique |
| `lib.axle` de câblage | déductible du système de fichiers |
| classes 100 % statiques | 133 `static fn` uniquement parce qu'il n'y a ni fonctions libres exportables ni namespaces |
| `new` devant les classes | le typeur sait déjà que c'est une classe |

Sur le dernier point de tableau : `Raw`, `Wide`, `WinClass`, `WinPump`, `WinRelative`, `Display`, `Primitives`, `Shader`, `Bmp`, `AssetFile`, `WindowFlags` — onze classes sans un seul champ. Ce sont des modules. Soit on autorise `pub fn` libre exportable, soit on assume un mot-clé `mod`/`namespace`.

---

## 5. Manques par rapport à la promesse « aussi agréable que TS »

Les trois briques existent dans le compilateur — lambdas, génériques utilisateur, `ArrayList<T>` / `HashMap<K, V>` — et **rien dans la lib ne les utilise**. `EventQueue` réimplémente un ring buffer, `Mesh` gère ses compteurs à la main, tout est `malloc<T>(n)` + un `i32` de longueur. Une capacité que le dev d'une lib graphique n'a pas trouvée est une capacité qui n'existe pas pour lui : le problème est la découvrabilité et l'ergonomie (les collections sont natives, opaques aux analyses, et ne s'itèrent pas), pas l'existence.

Manquent aussi : `arr.map/filter/forEach`, slices (`buf[a..b]`), tableaux 2D (`y * width + x` est écrit à la main **dix fois** dans `texture` + `target`), `assert`, un runner de tests (`axle test`), et un `///` en plus du `/** */` façon JSDoc.

---

## 6. Performance — le contrat n'est pas tenu

L'argument de vente est « l'optimisation totale de mon compilateur ». Or dans la boucle par pixel de `raster.axle` :

```axle
if (iw <= target.depthAt(x, y)) { continue; }   // 4 comparaisons de bornes + calcul d'index
target.shade(x, y, iw, Shader::fragment(...));  // re-teste les mêmes bornes, recalcule le même index
```

Chaque fragment paie deux fois le bounds-check et deux fois `y * width + x`. Les échappatoires existent (`getUnchecked` sous `unsafe`, `inline`) mais ne sont pas découvrables depuis la lib. Il manque :
- un `@nobounds` sur un bloc, ou une élision de borne prouvée sur `T[]` dynamique ;
- une garantie que `Vec3` (struct de 3 `f64`) est bien passée en registres et non par la pile ;
- de la vectorisation atteignable depuis ce code, pour un rasteriseur logiciel.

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

| # | Changement | § | Effort | Gain sur cette lib |
|---|---|---|---|---|
| 1 | Pointeurs de fonction C-ABI + appel d'une adresse runtime | 1.1 | élevé | débloque GPU, threads, callbacks, redimensionnement |
| 2 | `@repr(C)` + `sizeof<T>()` / `offsetof` | 1.2 | moyen | −271 lignes (`blob` + `layout`), fin de la corruption silencieuse |
| 3 | Coercitions élargissantes + index entier libre + littéraux contextuels | 2.5 / 2.6 | moyen | −100 casts environ |
| 4 | Division flottante IEEE (pas de trap) | 1.4 | faible | supprime les gardes epsilon de tout `math/` |
| 5 | Fermer le modèle `unsafe` (`extern "C" fn` + `ptr` depuis un entier) | 3.10 | faible | le confinement redevient réel |
| 6 | `pub const` traverse les crates (E0035) | 3.5 | faible | c'est un bug, pas une règle |
| 7 | `use …::*`, `pub use`, import par module + découverte des modules | 2.7 / 2.8 | moyen | −150 lignes d'import, plus de `lib.axle` |
| 8 | `Self::` dans son propre type + E0281 sur paramètre-classe | 3.3 / 3.7 | faible | deux frictions qui se lisent comme des bugs |
| 9 | Corps-expression `fn f() => …` + propriétés / champs lisibles | 2.13 / 2.14 | moyen | plusieurs centaines de lignes de getters |
| 10 | Canal d'échec : `Result` + `?`, ctor faillible, champ `@manual` diagnostiqué | 1.5 / 1.6 / 3.9 | élevé | tue les objets zombies restants et rend la libération apprenable |

---

## 9. Questions ouvertes

Ces points ne sont pas décidables depuis le code seul :

1. **Pourquoi `Camera` stocke `eyeX`/`eyeY`/`eyeZ` séparément** au lieu d'un champ `Vec3` ? Limitation (struct valeur en champ de classe ?) ou choix de la lib ? Si c'est une limitation, elle est majeure et je l'ai ratée.
2. **Le `for` accepte-t-il `i64` et un pas ?** Le ratio 5 `for` / 15 `while` laisse penser que non — l'itération de tableau, elle, existe.
