# Review du langage Axle — v2, vue depuis `smalt`

Base : le repo complet (`src/` = 15 359 lignes dont **7 867 de code réel**, 3 backends Win32/X11/Wayland, audio, + 6 exemples). Objectif inchangé : confort du dev, verbosité, cohérence.

---

## 0. Le delta depuis la review précédente

Presque tout ce qui bloquait a été corrigé, et bien corrigé. Pour mémoire :

| Point v1 | État |
|---|---|
| Pas de pointeur de fonction C | ✅ `extern "C" (…) => R`, dégradation d'un `fn` nommé, **vraie window procedure** |
| Pas de `repr(C)` | ✅ `extern "C" struct` + `@packed` + `sizeof<T>()` + `offsetof(T,f)` — les 271 lignes de table d'offsets ont disparu |
| Pas d'unsigned | ✅ `u8`/`u16`/`u32`/`u64`, `Raw::u16At` est redevenu **une** lecture |
| Pas d'inférence sur `let` | ✅ 294 `let` inférés |
| Négation unaire | ✅ zéro `0.0 - x` dans tout le repo |
| `+=` et famille | ✅ |
| Interpolation de chaîne | ✅ `"${path} is not a BMP"` |
| Méthodes sur primitives | ✅ `x.sqrt()`, `a.min(b)`, `f.abs()`, `v.floorToInt()` |
| `use` groupé | ✅ `use crate::kernel::{raw, blob, mem};` |
| Erreurs inutilisables | ✅ `! PlatformError` dans la signature, `?`, `try/catch`, exceptions typées |
| Pas de `defer` | ✅ et il porte son poids (`Bmp::read` : six sorties, un `defer`) |
| Libération non apprenable | ✅ `Closeable` + **E0511** — un chemin qui laisse fuir est une erreur de compilation |
| `pub const` cross-crate (E0035) | ✅ corrigé |
| Ordre de déclaration (E0006) | ✅ disparu des notes |
| `own` sur valeurs copiables | ✅ **zéro `own` dans 17 k lignes** |
| Defaults de champ | ✅ `pub repeat : bool = false;` → `Event { kind, timestamp }` |
| Système de modules / cfg | ✅ `[port.x]` + résolution par chemin : **pas un seul `#[cfg]`, pas un seul `use` portable qui nomme un OS** |

C'est un progrès considérable. Le langage est passé de « ne peut pas parler au monde réel » à « a fait tourner un backend Wayland écrit à la main, tables d'interface comprises ». Le reste de cette review porte sur ce qui reste, et l'essentiel s'est **déplacé** : les nouveaux points douloureux sont ceux que les anciens masquaient.

---

## 1. Métriques (7 867 lignes de code)

| Mesure | Valeur | Verdict |
|---|---|---|
| `(*x).champ` — déréférencements explicites | **527** | **le nouveau problème n°1** |
| `let x : ptr<T> = expr as ptr<T>` | **121** | type écrit deux fois, 121 fois |
| Casts réels | **428** (1 / 18 lignes) | ratio à peine meilleur qu'en v1 |
| Blocs `unsafe` | **171** | souvent pour une seule instruction |
| `let` annotés / inférés | 268 / 294 | l'inférence existe, la moitié du code ne peut pas s'en servir |
| Lignes `use` | 366 (4,6 %) | mieux que 6,8 %, encore beaucoup |
| `x: x` redondants | **75** | pas de field shorthand |
| `floorToInt() as i32` | **37** | l'API renvoie le mauvais type |
| `match` dans tout `src/` | **14** | anormalement bas — §3.1 explique pourquoi |
| Ternaires | **0** | l'opérateur n'existe pas |
| Génériques définis par l'utilisateur | **0** | en 17 k lignes |
| Closures | **0** | idem |
| Conteneurs (Vec/List/Map) | **0** | tout est `malloc<T>(n)` + un compteur |
| Assertions à la compilation | **0** | → ~300 lignes de vérification *à l'exécution* |

---

## 2. Le nouveau problème n°1 : `ptr<T>` est un citoyen de seconde zone

C'est de loin le plus gros gisement de verbosité restant, et il est concentré exactement là où le langage vient de gagner sa crédibilité (les backends).

### 2.1 Pas d'auto-déréférencement, pas de `->` — 527 sites

```axle
(*st).closePending = 1;
(*st).width = (lParam & 0xFFFF) as i32;
magic = (*h).file.bfType as i32;
(*iface).methodCount = methodCount as i32;
```

C'est du C89 dans un langage qui écrit `"${path} is not a BMP"` deux lignes plus haut. Rust déréférence automatiquement (`st.closePending`), C++ a `->`, Zig a `.*`. Ici on paie deux caractères et une paire de parenthèses **527 fois**, et on les paie dans le code le plus dense en erreurs du projet.

**Correctif : `st.closePending` quand `st : ptr<T>`.** Le compilateur sait que c'est un pointeur, l'écriture n'est ambiguë avec rien.

### 2.2 Le type est écrit deux fois — 121 sites

```axle
let st : ptr<WinProcState> = raw as ptr<WinProcState>;
let h  : ptr<BMPHEADER>    = data.at() as ptr<BMPHEADER>;
let m  : ptr<WlMessage>    = recordAt(base, i, sizeof<WlMessage>()) as ptr<WlMessage>;
```

L'inférence existe partout ailleurs mais ne peut pas aider ici : `as ptr<T>` fournit déjà le type, et l'annotation le répète. **`let st = raw as ptr<WinProcState>;` doit suffire** — c'est juste l'inférence appliquée au résultat d'un cast. 121 lignes raccourcies de moitié.

### 2.3 Pas d'arithmétique ni d'indexation sur `ptr<T>`

`recordAt(base, i, stride)` est un helper maison — 10 appels — parce que `p + i` et `p[i]` n'existent pas sur un pointeur typé. Et c'est la raison d'être de **`kernel/mem.axle` en entier** (250 lignes, 20 méthodes) : une API d'adressage en `i64` qui refait à la main ce que le langage devrait faire.

```axle
// aujourd'hui
static fn wordOf(base : i64, index : i64) : i32 {
    unsafe {
        let slot : ptr<i32> = (base + index * MEM_WORD_BYTES) as ptr<i32>;
        return *slot;
    }
}
// attendu
p[index]
```

Le commentaire de `mem.axle` justifie même le choix : *« un type pointeur qui devrait être casté à chacun de ces sites rendrait le code moins lisible et pas plus sûr »*. C'est exact — et c'est un aveu que `ptr<T>` n'est pas utilisable pour ce à quoi il sert. Avec `p + n` et `p[i]` typés, `Mem` disparaît et `Surface::base()` renvoie un `ptr<i32>` au lieu d'un `i64` nu.

### 2.4 Un `ptr<T>` ne se stocke apparemment pas dans un champ

`WinProcBlock` (win_proc.axle) contient **onze méthodes**, et chacune commence par la même ligne :

```axle
let st : ptr<WinProcState> = self.mem.at() as ptr<WinProcState>;
```

Onze fois, dans un fichier, pour un pointeur qui ne change jamais. Même schéma dans `wl_win_state`, `wl_drawable`, `x_decode`. Si c'est une limite (un champ ne peut pas être `ptr<T>`), c'est à lever ; si c'est un choix de la lib, le langage ne le décourage pas assez pour que trois backends l'aient adopté indépendamment.

### 2.5 Le total

Ces quatre points, mis bout à bout, valent grosso modo **800 lignes** sur 7 867 — 10 % du projet — et ils tombent tous dans le seul endroit où une erreur est une corruption mémoire silencieuse.

---

## 3. `unsafe` est un bloc-instruction, pas une expression

### 3.1 La conséquence directe : le pré-déclaré-puis-assigné

`Bmp::read`, en l'état :

```axle
let bpp : i32 = 0;
let width : i32 = 0;
let rawHeight : i32 = 0;
let magic : i32 = 0;
let compression : i32 = 0;
unsafe {
    let h : ptr<BMPHEADER> = data.at() as ptr<BMPHEADER>;
    magic       = (*h).file.bfType as i32;
    compression = (*h).info.biCompression as i32;
    bpp         = (*h).info.biBitCount as i32;
    width       = (*h).info.biWidth;
    rawHeight   = (*h).info.biHeight;
}
```

Douze lignes pour lire cinq champs. Et c'est **la raison pour laquelle 268 `let` restent annotés** : un `let` qu'on doit déclarer avant le bloc n'a pas d'initialiseur à inférer, donc il faut écrire le type *et* une valeur bidon.

Avec `unsafe` comme expression :

```axle
let h = unsafe { data.at() as ptr<BMPHEADER> };
let magic = h.file.bfType as i32;
let bpp   = h.info.biBitCount as i32;
```

### 3.2 Et pas de `unsafe fn`

171 blocs `unsafe` dans un projet où des fichiers entiers (`raw.axle`, `mem.axle`, `wl_table.axle`) sont unsafe de bout en bout — chaque méthode rouvre son bloc. `unsafe fn` (ou `unsafe class`) supprimerait une centaine de niveaux d'indentation et rendrait le `grep unsafe` *plus* lisible, pas moins : un fichier marqué unsafe une fois est plus honnête que trente blocs.

### 3.3 Le modèle reste percé, comme en v1

`Raw::at(a : i64) : ptr` est **safe** et fabrique un pointeur depuis n'importe quel entier. Les fonctions importées par `extern "C" from` s'appellent **sans `unsafe`** — `wl_proxy_marshal_array_flags`, `SetCursorPos`, `libc_free` sont invoquées depuis du code ordinaire. Le badge « unsafe: OS edge only » du README décrit une discipline de la lib, pas une propriété que le compilateur garantit.

**Correctif : tout appel à une fonction `extern "C"` est unsafe.** C'est ce que fait Rust, et c'est ce qui rendrait le confinement vrai plutôt que documenté.

---

## 4. Les manques qui coûtent le plus, hors pointeurs

### 4.1 `match` n'a pas d'alternatives `A | B` — et ça se voit

**Zéro `|` dans un motif sur 17 000 lignes.** Résultat, `msg_decode::handle`, qui est *par nature* une table de traduction, est écrit en cascade de `if`+`return` :

```axle
if (message == WM_KEYDOWN || message == WM_SYSKEYDOWN) { … return; }
if (message == WM_KEYUP   || message == WM_SYSKEYUP)   { … return; }
if (message == WM_CHAR) { … return; }
if (message == WM_MOUSEMOVE) { … return; }
…
```

Et `win_proc::windowProc` pareil, six `if (m == WM_x)` d'affilée. Le `match` existe, il accepte même des identifiants de constante en motif (`X_BUTTON_RIGHT => …`), il est une expression — mais sans `|` il ne sert que pour les tables un-pour-un (14 usages, tous des lookups de scancode). **Ajouter `A | B =>` et des gardes `if`** ferait basculer tout ce code, et c'est le code où une ligne oubliée est un bug d'input.

### 4.2 Pas de ternaire, pas de `if` expression

```axle
let notches = 0 - WHEEL_NOTCH;      // 4 lignes
if (value < 0) {
    notches = WHEEL_NOTCH;
}
// attendu : let notches = value < 0 ? WHEEL_NOTCH : -WHEEL_NOTCH;
```

Ce schéma revient partout (`sourceRow`, `minimised`, `topDown`, `l`, `f`…). Accessoirement il oblige à annoter le `let` et l'empêche d'être `const`. Un `?:` ou un `if` expression à la Rust ferait le travail.

### 4.3 Les paramètres ne sont toujours pas réassignables

```axle
fn shade(lum : f64) : i32 {
    let l : f64 = lum;          // copie pour pouvoir clamper
    if (l > 1.0) { l = 1.0; }
```

Huit sites, et **la majorité sont dans les exemples** — c'est-à-dire dans le code que voit un nouveau dev. `fn shade(mut lum : f64)` ou le shadowing (`let lum = lum.min(1.0)`) règlent ça. C'était déjà dans la v1 ; c'est le seul point ergonomique de la v1 qui n'a pas bougé.

### 4.4 Pas d'`assert` à la compilation → 300 lignes de vérification à l'exécution

`sizeof<T>()` et `offsetof(T,f)` existent maintenant. Ce qui manque, c'est de pouvoir les tester **quand ils sont connus** :

```axle
static_assert(sizeof<MSG>() == 48, "MSG a bougé");
```

Faute de quoi le projet contient `sys/win32/win32_layout_check.axle` (4,6 K), `sys/x11/x11_layout_check.axle` (5,5 K), `Bmp::verifyLayout()`, plus la plomberie qui les remonte — `SysApp::checkRecords()` → `Platform::checkRecords()` → un exemple `proc_check` qui les appelle. Environ **300 lignes et une méthode publique de l'API** pour remplacer six lignes d'assertions statiques. Ces fichiers sont très bien écrits, et ils ne devraient pas exister.

### 4.5 Toujours pas de surcharge d'opérateurs

```axle
camera.translate(move.normalized().scaled(step));
Mat4::translation(v).mul(Mat4::rotationY(spin)).mul(Mat4::rotationX(spin * 0.55));
```

`vec.axle` en tête de fichier : *« Axle has no operator overloading, so every operation is a named method »*. Pour un langage vendu à des gens qui font de la 3D et qui fuient Rust/C++, c'est le confort le plus visible qui manque. Limité aux `struct` valeur, en opt-in explicite (`operator +`), il n'y a pas de risque d'abus à la C++.

### 4.6 Toujours pas de field shorthand — 75 sites

```axle
return Vec3 { x: x, y: y, z: z };
return Vec2 { x: self.x + o.x, y: self.y + o.y };   // celui-là est légitime
```

`Vec3 { x, y, z }` supprime 75 répétitions littérales. Les defaults de champ étant arrivés, c'est la moitié qui manque encore.

### 4.7 Pas de `_` pour un paramètre inutilisé

```axle
pub(crate) fn onModifiers(data : ptr, keyboard : ptr, serial : u32,
    depressed : u32, latched : u32, locked : u32, group : u32) : void {
}
```

Sept paramètres, corps vide — c'est une signature imposée par le protocole. Sans `_data`, `_serial`, soit le compilateur ne dit rien (et alors il ne prévient jamais d'un vrai paramètre oublié), soit il se plaint et on ne peut pas le faire taire. Les deux sont mauvais.

### 4.8 La division qui trap — inchangée

Toujours documentée comme *le* piège dans `vec.axle`, `mat.axle`, `raster.axle`, `timer.axle`. Toujours des gardes epsilon dans chaque fonction qui divise. Mon avis n'a pas bougé : pour l'entier c'est défendable, **pour le flottant c'est contraire à IEEE-754 et hostile au code graphique**, qui compte sur `inf`/`NaN`. Un pixel bizarre devient un crash de jeu.

### 4.9 Enum à payload : le blocage est nommé mais pas levé

Le README le dit : *« a payload-bearing enum cannot carry another payload-bearing enum »*. Donc `Event` reste un struct plat de 13 champs avec un tableau markdown en doc pour dire lesquels sont valides selon le `kind`. La justification donnée (« c'est un choix du producteur, une table se lit comme une table ») est honnête mais reste une rationalisation d'une contrainte : personne ne choisit spontanément une union non typée quand la vraie est disponible.

### 4.10 Trait toujours impossible en type de champ

Inchangé depuis la v1 : *« The trait is used at parameter positions, never as a field type »*. Donc pas de backend stockable, pas de liste hétérogène, pas de système de plugins. Les trait objects (`dyn` / `box<RenderDevice>`) restent le manque structurel.

### 4.11 Pas de test runner

`self_check`, `proc_check`, `audio_check` sont des **exemples** qui renvoient des codes d'erreur numérotés (`return 1;` … `return 17;`). C'est un framework de test réimplémenté à la main, sans nom de test, sans rapport, sans `axle test`. Pour un langage à ce niveau de maturité, c'est la pièce manquante la plus visible de l'outillage.

### 4.12 Toujours zéro générique, zéro closure, zéro conteneur

`<T>` apparaît 4 fois, toutes dans `malloc<T>` et `sizeof<T>` — des builtins. Aucune fonction ni aucun type générique défini par l'utilisateur en 17 000 lignes. Aucune closure. Aucun `Vec`/`List`/`Map` : `EventQueue` réimplémente un ring buffer, `Mixer` gère 32 voix par index, `blit_scale` gère un scratch « grown on demand and never shrunk » à la main.

Soit ces choses n'existent pas — et c'est alors le plus gros écart restant avec « aussi agréable que du TS ». Soit elles existent et sont assez inconfortables pour qu'un projet de 17 k lignes n'en ait utilisé aucune, ce qui revient au même.

---

## 5. Nommage, chemins, stdlib

### 5.1 Trois allocateurs, trois vocabulaires

```
malloc<T>(n) / free(x)          — tableau borné, géré par le destructeur
Mem::take / Mem::release        — adresse i64 nue, non bornée
libc_malloc / libc_free         — le vrai malloc
```

`malloc<T>(n)` renvoie un tableau **vérifié et automatiquement libéré**. Le nommer `malloc` était une erreur en v1 et l'est toujours, d'autant qu'il coexiste maintenant avec un `Mem::take` qui, lui, est bien un malloc. Proposition : `Array::of<T>(n)` ou `new i32[n]` pour le premier, et laisser `malloc`/`free` au monde libc.

### 5.2 `floorToInt()` renvoie un `i64` — 37 `as i32` derrière

```axle
let r : i32 = (40.0 + 215.0 * l).floorToInt() as i32;
```

Le nom dit « Int », le type dit `i64`, l'appelant veut un `i32`. Ou bien `floorToI32` / `floorToI64`, ou bien `f.floor() : f64` et un cast explicite unique — mais pas les deux moitiés du problème en même temps.

### 5.3 L'indexation de tableau est incohérente sur le type

```axle
self.items[((self.head + self.count) % slots) as i64] = e;   // cast obligatoire
self.voices[i] = Voice { … };                                 // i : i32, pas de cast
self.colour[(y as i64) * self.w + x] = packed;                // mixte
```

Trois régimes dans le même projet. Une règle simple — **l'index accepte n'importe quel type entier, le compilateur promeut** — supprime la question et une part des 428 casts.

### 5.4 Deux régimes de chemins

Dans la lib : `use crate::video::wayland::wl_win_state::WlWinState;`
Dans un exemple : `use config::halfW;` — module frère, sans `crate::`.
Et depuis l'extérieur : `use smalt::{Platform, …}` — tout à plat.

Trois conventions. Par ailleurs, l'exemple ouvre sur une ligne de 220 caractères :

```axle
use smalt::{Platform, PlatformError, Window, Clock, FramePacer, Events, Event, EventKind, Scancode, Color, SoftDevice, Camera, Mesh, Primitives, Texture, Material, DirectionalLight, Mat4, Vec3, WINDOW_RESIZABLE};
```

Un **prélude** (`use smalt::prelude::*`) est exactement fait pour ça, et l'exemple `donut3d` montre l'autre extrême — huit `use config::x;` d'affilée alors que le groupement existe. Il manque le glob `use x::*` et une convention de prélude.

### 5.5 Le chemin de module ment sur l'emplacement du fichier

`use crate::platform::sys_clock::SysClock;` résout vers `platform/win32/sys_clock.axle` ou `platform/posix/sys_clock.axle`. Le mécanisme est **excellent** (§7), mais un lecteur qui cherche le fichier ne le trouve pas au chemin écrit, et aucun marqueur dans la source ne dit « ceci est un seam ». Une syntaxe qui le signale — `use crate::platform::port::sys_clock`, ou un `seam` dans la déclaration — coûterait un mot et supprimerait la surprise.

### 5.6 Pas de convention de constantes appliquée

294 constantes en `SCREAMING_SNAKE`, 38 en `camelCase` (`twoPi`, `halfW`, `tubeR`, `levelRows`) — et toutes les camelCase sont dans les exemples. Un linter/formateur officiel (`axle fmt`) trancherait une fois pour toutes ; là, le style du dev débutant est celui du répertoire qu'il lit en premier.

### 5.7 `std::numeric::math` importé et jamais nommé

```axle
use std::numeric::math;   // 11 fichiers
…
math::pi()                // 1 seul appel dans tout le repo
```

Onze imports pour un usage. Les fonctions sont passées en méthodes (`x.sin()`) — très bien — mais du coup l'import du module reste nécessaire sans que rien ne le montre à la lecture. Si `x.sin()` requiert que `math` soit importé, c'est un import invisible : le lecteur ne peut pas savoir pourquoi la ligne est là. Les méthodes sur primitives devraient être dans le prélude implicite.

### 5.8 `pub(crate)` : 232 usages, et un besoin non couvert

C'est visiblement la bonne granularité et elle est bien utilisée. Mais `tools/check_seam.sh` — **6,7 K de bash** — existe pour faire respecter « aucun fichier hors d'un répertoire de port ne nomme un OS ». C'est une règle de visibilité, exprimée en shell parce que le langage ne sait pas la dire. Une visibilité de répertoire (`pub(dir)`, ou un `[port]` qui rend ses modules invisibles depuis la moitié portable) déplacerait la règle du CI vers le compilateur. Le script est très bien fait, y compris son `--selftest` ; le problème est qu'il faille l'écrire.

---

## 6. Overkill / à retirer

| Élément | Raison |
|---|---|
| `>>>` | les unsigned sont arrivés ; `>>` sur `u32` fait le même travail. Deux opérateurs pour une opération, et 15 usages restants qui mélangent les deux mondes |
| `let x : ptr<T> = e as ptr<T>` | le type est déjà dans le cast |
| `unsafe` par méthode dans un fichier intégralement unsafe | `unsafe fn` / `unsafe class` |
| `Mem` (250 lignes) | disparaît avec `p[i]` et `p + n` typés |
| les trois `*_layout_check` (~300 lignes) | disparaissent avec `static_assert` |
| classes purement statiques | 190 `static fn` sur 756 — `Raw`, `Mem`, `Bmp`, `Primitives`, `Shader`, `Win32Layout`, `EvdevKeymap`, `WinKeymap`… restent des namespaces déguisés. Les fonctions libres existent pourtant (`windowProc`, `putMessage`, `recordAt`, `buttonOf` en sont) : le langage propose donc **deux** façons de grouper des fonctions et la lib hésite entre les deux d'un fichier à l'autre |

---

## 7. Ce qui est franchement excellent

À dire clairement, parce que c'est rare :

- **Le système de ports.** `[port.x11] when = { os = "linux" } dirs = [...]` avec résolution par chemin, une seule condition, priorité par étroitesse, refus explicite des recouvrements ambigus, et `axle ports` qui imprime la table. **Aucun `#[cfg]` dans 17 000 lignes et trois backends.** C'est meilleur que Rust sur ce point précis, et de loin. À documenter comme argument de vente.
- **`Closeable` + E0511.** Une fuite est une erreur de compilation, pas un bug trouvé six mois plus tard. Combiné à `defer`, ça donne du code où on voit la libération et où on ne peut pas l'oublier. C'est un meilleur compromis que le RAII silencieux pour du code qui donne des adresses à un OS.
- **`extern "C" struct` + `sizeof` + `offsetof` + le type de la procédure dans le champ.** `pub lpfnWndProc : extern "C" (ptr, u32, u64, i64) => i64;` — une procédure de mauvaise signature est un diagnostic à la ligne d'affectation. C'est exactement ce qu'il fallait.
- **E0748 : un `fn` qui throw est refusé à la frontière C.** Le genre de règle qu'un langage plus vieux aurait laissée en convention de documentation.
- **Le contrat d'erreur dans la signature** (`fn run() : i32 ! PlatformError`) plus `?` plus `catch e : Type`. Lisible, vérifié, et sans le bruit du `Result<T,E>` partout.
- **Les enums à discriminant explicite typé** (`enum Scancode : i32`), toujours parfaits pour la FFI.
- **Les méthodes sur primitives** (`x.sqrt()`, `a.min(b)`) : lecture gauche-à-droite, plus de `Math::minF64`.

Le `main` de `spinning_cube` est aujourd'hui plus lisible que son équivalent SDL en C ou en Rust. C'était l'objectif ; il est atteint pour la couche haute.

---

## 8. Top 10 par ratio impact / effort

| # | Changement | Effort | Gain mesuré sur ce repo |
|---|---|---|---|
| 1 | Auto-déréférencement de `ptr<T>` (`st.champ`) | faible | 527 sites |
| 2 | Inférence sur `let x = e as ptr<T>` | trivial | 121 sites |
| 3 | `unsafe` comme **expression**, + `unsafe fn` | moyen | débloque l'inférence sur ~150 `let`, supprime le pré-déclaré-assigné |
| 4 | `A \| B =>` et gardes dans `match` | faible | transforme les 3 cascades de `if` du décodage d'input |
| 5 | `p[i]` et `p + n` sur `ptr<T>` | moyen | supprime `Mem` (250 lignes) et `recordAt` |
| 6 | `static_assert` | faible | supprime ~300 lignes et une méthode d'API publique |
| 7 | Ternaire ou `if` expression | trivial | schéma récurrent, + rend les `let` inférables |
| 8 | Field shorthand `Vec3 { x, y, z }` | trivial | 75 sites |
| 9 | Surcharge d'opérateurs sur les struct valeur | moyen | rend `math/` et tout code 3D lisible — le confort le plus demandé par la cible |
| 10 | `axle test` + `static_assert` + `axle fmt` | moyen | l'outillage est la dernière pièce manquante |

À faire en plus, hors classement parce que plus lourd : **appel `extern "C"` = unsafe** (§3.3), **trait objects** (§4.10), **génériques + closures + conteneurs** (§4.12), **division flottante IEEE** (§4.8).

---

## 9. Questions

Je ne peux pas trancher depuis le code seul :

1. **Un champ de classe peut-il être un `ptr<T>` ?** Le motif de `WinProcBlock` (11 re-casts identiques) suggère que non, ou que c'est découragé.
2. **Les génériques utilisateur existent-ils ?** Zéro `fn f<T>` ou `class C<T>` en 17 k lignes.
3. **Les closures sont-elles utilisables ?** Le README dit que la valeur `{ code, env }` « permet à une lambda capturante et à un `fn` nu de partager une forme d'appel » — donc elles existent. Aucune n'est écrite. Pourquoi ?
4. **`match` accepte-t-il déjà `|` et je l'ai raté ?** Zéro occurrence, et `msg_decode` est écrit comme s'il ne l'acceptait pas.
5. **Le `for` accepte-t-il un pas, un `i64`, l'itération d'un `T[]` ?** 22 `for` contre 23 `while`, et les `while` restants ressemblent à des cas que le `for` ne couvre pas.
6. **Existe-t-il un `axle fmt` / `axle test` / `axle doc` ?** Le format des commentaires (`/** */`) suggère un générateur de doc ; rien dans le repo ne l'invoque.
7. **`x.sin()` exige-t-il vraiment `use std::numeric::math;` ?** Onze fichiers l'importent pour un seul appel `math::pi()`. Si oui, c'est un import invisible ; si non, ce sont onze imports morts et le compilateur devrait le dire.
8. **`Shared` / `Weak` sont mentionnés dans le README comme charges possibles d'un enum — que sont-ils ?** Comptage de références ? Zéro usage ici, donc pas jugeable.
