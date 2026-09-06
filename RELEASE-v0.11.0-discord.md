:rocket: **Axle v0.11.0 — un chemin de module, une implémentation par plateforme**

> Axle n'a pas de langage d'expressions `cfg` : une unité de compilation est la fermeture des `use` d'un fichier, et une grammaire booléenne d'attributs serait un second modèle à côté. Ce dont une bibliothèque posée sur un OS a besoin est plus étroit et tient dans le modèle qui existe.
> 
> **:electric_plug: Les ports.** Un crate déclare ses backends dans `axle.toml`. `use crate::video::sys_window;` atteint alors `video/win32/…` ou `video/x11/…`, sans que la source nomme ni l'un ni l'autre. Deux contrôles tiennent l'arrangement : chaque port fournit chaque seam promis, et deux ports d'un même seam offrent la même surface — une fonction qu'un backend exporte et pas l'autre est prise **avant** que l'autre cible soit construite.
> 
> **:dart: `@target(os = windows)`** porte la même règle sur une déclaration. Le filtre passe avant qu'un seul nom soit enregistré, et c'est ce qu'une expression booléenne ne peut pas faire : une déclaration que la cible ne retient pas n'est jamais typée, donc elle peut appeler une API que cette cible n'a pas. Les axes sont clos — une clé que rien ne reconnaît est **E0757**, pas une déclaration qui ne s'applique nulle part en silence. Et `target::os` donne les mêmes faits comme *valeur*, réduite à un littéral avant qu'aucune passe la voie.
> 
> **:mag: `axle ports`** imprime les promesses, chaque port avec son prédicat, lequel est actif, et une matrice seam × port nommant le fichier à écrire pour chaque trou. **`axle check --target`** analyse la source de *l'autre* backend, sans chaîne croisée — c'est ainsi qu'un hôte Windows trouve une faute dans son port X11.
> 
> **:ladder: Une rupture : un champ est privé tant qu'il ne dit pas le contraire.** Promise depuis le début, appliquée nulle part. Cinq barreaux : la classe qui déclare, `pub(derived)` (elle et ses héritiers), `pub(file)`, `pub(crate)`, `pub`. Le défaut suit la forme de déclaration — une `class` cache son état, une `struct` **est** son état, donc ses champs non marqués appartiennent au fichier. **E0004** nomme le champ, sa classe, le barreau et le marqueur qui l'élargit.
> 
> **:broom: Des correctifs qui changent un comportement.** Un diagnostic nomme enfin le fichier qui l'a produit, et sa vraie ligne, au lieu d'une concaténation que personne n'a écrite. Un champ hérité n'est plus à deux offsets selon la classe compilée. Un `T[]` déclaré non assigné ne segfaute plus à sa libération. Un `defer` s'exécute pendant que les liaisons qu'il nomme sont entières.

```toml
[port.win32]
when = { os = "windows" }
dirs = ["win32"]
```
```rust
use crate::video::sys_window;   // win32/ ou x11/, selon la cible

@target(os = linux)
fn pageSize() : i32 { return sysconf(SC_PAGESIZE); }

class Account {
    pub owner       : string;   // partout
    pub(crate) tag  : i64;      // ce crate
    pub(derived) id : i64;      // Account et ses héritiers
    balance         : i64;      // Account seule
}
```
