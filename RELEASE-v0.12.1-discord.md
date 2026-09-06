:wrench: **Axle v0.12.1 — libérer ce qui a été obtenu, et rien d'autre**

> Un corps libérait tout ce qu'il nommait : un tampon rendu par un getter — encore possédé par l'objet — était libéré par un appelant qui ne l'a jamais obtenu, une fois par appel et encore à la destruction.
> 
> **:key: L'origine s'énonce.** Une libération n'est inscrite que contre une mémoire obtenue ici : une allocation faite sur place, un appel prouvé rendre une valeur fraîche, un paramètre `own` transféré. Ce que rien ne prouve frais n'est libéré par personne — donc une fuite, pas une double libération. La preuve traverse le graphe d'appels : tout retour à propriétaire unique la transmet (`T[]`, `Weak<T>`, enum, struct).
> 
> **:arrows_counterclockwise: Une réaffectation ne prend plus les alias du nom qu'elle déplace.** `let b = a` fond deux noms en un stockage, `a = c` ne fond rien — les deux étaient traités pareil, donc le tampon abandonné perdait son libérateur : fuite au niveau supérieur, **double libération** dans une branche.
> 
> **:bomb: Un `match` en dernière position d'une fonction à valeur de retour compile.** Un bras qui `return` n'a pas de valeur pour typer le `match` : le tout était typé sans valeur, la valeur rendue disparaissait, la fonction sortait par sa fin. Et l'UB n'est pas local — l'optimiseur a supprimé l'arête de sortie d'une boucle `for` sans rapport, et le binaire tournait sans fin.
> 
> **:broom: Et le reste.** Un `catch` qui ne rend rien et ne sort pas est refusé (E0001). Une concaténation `[ ...a, ...b ]` rend son tampon et ses références d'éléments. Un champ `pub static` d'une classe `pub` se lit depuis une crate dépendante. Un champ typé enum, ou plus large que la valeur écrite, la reçoit à la forme du slot.

```rust
class Frame {
    pixels : i32[];
    pub fn pixels(self) : i32[] { return self.pixels; }
}

fn main() : i32 {
    let f : Frame = new Frame(8);
    fill(f.pixels(), 1);   // le tampon de la frame — plus libéré ici
    return 0;
}
```
