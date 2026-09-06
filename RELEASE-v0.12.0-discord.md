:rocket: **Axle v0.12.0 — une méthode est sur la même échelle que ses champs**

> v0.11.0 a rendu un champ privé tant qu'il ne dit pas le contraire, et a laissé l'autre moitié d'une classe ouverte : une méthode ne portait aucune visibilité. La confidentialité s'écrivait par **renommage** — un préfixe `__`, refusé de l'extérieur par E0519 — donc promouvoir un helper voulait dire éditer chaque site d'appel, et `pub(file)` sur une méthode était **inexprimable**.
> 
> **:ladder: Une seule règle pour les deux moitiés.** Un membre appartient à la classe qui le déclare tant qu'un marqueur ne l'élargit pas, et le marqueur est le même mot des deux côtés : `pub(derived)`, `pub(file)`, `pub(crate)`, `pub`. Deux membres sont dispensés et n'en prennent aucun : un **constructeur** (une classe qu'on peut nommer est une classe qu'on peut construire) et un **membre de trait**, aussi visible que le trait qu'il implémente. **Rupture** : une méthode appelée hors de sa classe — depuis `main`, depuis une classe sœur du même fichier — a besoin d'un marqueur. E0004 les nomme une par une.
> 
> **:seedling: Un champ de classe peut porter un initialiseur.** `n : i32 = 5;` tourne enfin (E0746 retiré). Il est préfixé au corps de chaque constructeur, dans l'ordre de déclaration, après un `super(…)` de tête — donc il s'évalue dans la portée de la classe, et les instructions du constructeur l'emportent. Une classe qui en déclare et n'a pas de constructeur en reçoit un.
> 
> **:pushpin: Un champ `static`.** Une case pour la classe au lieu d'une par instance, lue à travers la classe : `Limits::MAX_SIZE`. Zéro place dans une instance, zéro offset de GEP, initialiseur constant obligatoire — rien ne construit une case de classe par objet, donc il n'existe aucun moment plus tard où lui donner une valeur. Un champ de `struct` et une variante d'`enum` le refusent, là où le parser le consommait et le jetait.
> 
> **:broom: Et des correctifs qui changent un comportement.** Une lecture après une écriture en masse — ou après un appel — voit enfin ce qui a été écrit. Un objet construit par la bibliothèque standard est dispatchable dans votre code (l'étiquette RTTI vient du nom, plus d'un index qui ne voulait dire quelque chose que dans son module). Une classe stdlib est vue implémenter ses traits — **E0511** atteint donc des ressources qu'il ne voyait pas. Un `T[]` re-lié écrit le buffer qu'il nomme. Un appel de méthode sur un receveur `T | null` est refusé au lieu de compiler, `obj?.field` atteint un champ de n'importe quel type et `obj?.method()` tout receveur. Trois fuites de propriété — `f(g())`, `f(new T())`, un constructeur qui écrit deux fois le même champ — et deux miscompilations d'aliasing : plus de `memcpy` chevauchant quand `&a` est sorti, plus de libération d'un local `string` dont l'adresse a été prise.

```rust
class Cache {
    entries          : i32 = 0;                 // Cache seule
    pub(file) hits   : i32 = 0;                 // ce fichier
    static MAX_SIZE  : i32 = 1024;              // une case pour la classe

    fn grow(mut self, n : i32) { … }            // Cache seule
    pub(file) fn stats(self) : i32 { … }        // ce fichier
    pub fn get(self, k : string) : i32 { … }    // partout
}

fn main() : i32 {
    let c : Cache = new Cache();   // les initialiseurs tournent
    return Cache::MAX_SIZE;
}
```
