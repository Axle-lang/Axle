# Le contrat mémoire cible — propriété, partage, libération, palier

> **Statut : en partie livré, sous d'autres orthographes.** Extrait le 2026-11-07 de `reviews/axle-api-incoherences-2026-11.md`
> (§8–§9), où il tenait lieu de « cible ». Livré le 2026-11-06 : `share x` / `share new T(…)`, `unshare s` (et non `.intoOwned()`),
> `downgrade s` / `upgrade w` (verbes préfixes, et non des méthodes), `new T[n]` (plus de `malloc` côté utilisateur), `drop x;` (statement préfixe),
> et le refus des qualificatifs `own` / `shared` de champ. Les sous-sections d'allocation, de partage et de libération manuelle,
> devenues de la documentation, ont été retirées : le comportement est dans `docs/src/memory/shared.md` et
> `.claude/docs/memory/ownership/transitions.md`.
>
> **Encore ouvert** : le marqueur `own x` au site d'appel (décidé supprimé, `§484`), `own` sur un paramètre `Shared<T>` (devrait être une erreur, `§484`),
> `new T[n](v)` avec remplissage, `drop a;` sur un buffer d'éléments possédants (`§484`), `new stack|arena|heap T(…)` (M-13 de la revue longue) et le bloc
> `arena { … }`, ci-dessous. Les lignes de la surface cible (§9) qui écrivent encore `.intoOwned()`, `.downgrade()`, `.upgrade()` se lisent
> `unshare s`, `downgrade s`, `upgrade w`.

## 8. Le contrat mémoire cible : share, own, malloc, free

Quatre questions, quatre réponses. Le reste de la surface doit s'y plier.

| Question | Verbe | Consomme ? |
|---|---|---|
| allouer un possédé | `new T(…)` / `new T[n]` | — |
| passer la propriété | `own p : T` (callee) ; `own x` au site (optionnel) | oui, le binding source |
| partager | `share x` | oui, la valeur source |
| reprendre l'unique | `unshare s` | oui, le handle |
| libérer maintenant | `drop x` | oui, le binding |
| libérer à la sortie du bloc | `defer` | à l'exécution |
| `malloc` / `free` | **absents de la surface** | — |

### 8.2 Propriété — `own` est un contrat de paramètre, pas un opérateur

```axle
fn read(p : Point) : i32        { … }   // borrow (défaut)
fn update(mut p : Point)        { … }   // borrow mutable, écriture visible
fn consume(own p : Point)       { … }   // prend la propriété
class C { fn close(own self) { … } }    // consomme le receiver

let p = new Point(1, 2);
consume(p);              // déplace p ; toute lecture ensuite est E0501
consume(own p);          // ✓ marqueur de site vérifié (même appel, explicite)
read(own p);             // ✗ E0xxx : `read` ne prend pas la propriété
```

`own(x)` **n'existe pas** : une valeur possédée l'est déjà, et forcer un
`Shared` à redevenir possédé peut échouer — c'est `unshare`, pas un
cast.

**En retour, pas de `own`** : un retour est déjà possédé par l'appelant.

```axle
fn make() : Cache        { return new Cache(); }   // le caller possède
fn makeShared() : Shared<Cache> { … }              // le caller co-possède

fn takeBuf(own self) : i32[] { return self.buf; }  // sortir un champ = consommer le receiver
```

Un `fn f() : own T` serait au mieux un no-op, au pire un mensonge : il
suggérerait une distinction que le type ne fait pas.

#### Comment `arena { }` est branché

```axle
arena {
    let tmp = new arena Buffer(4096);
    process(tmp);
}   // finaliseurs en ordre inverse, puis reset au mark
```

- **Entrée** : `axle_arena_mark()` rend un slot de mark (pile de marks par
  thread, déjà utilisée par l'arène de fonction).
- **Sortie** : sur fall-through, `return`, `throw`, `break` ou `continue`, les
  finaliseurs enregistrés dans la région tournent en ordre inverse, puis
  `axle_arena_reset_to_mark(mark)`.
- **Imbrication** : chaque bloc empile son mark ; un `return` traverse tous les
  blocs ouverts, les marks se dépilent en LIFO.
- **Placement** : `new arena T(…)` est placé dans la région ; `new heap` et
  `share` en sortent et ne sont pas libérés par le reset. Une valeur d'arène ne
  peut pas s'échapper du bloc — même règle que l'arène de fonction, avec un
  diagnostic si elle est pinnée `new arena`.
- **Coût** : un mark + un reset par bloc (les deux appels existent déjà) ; le
  compilateur les omet si le bloc n'alloue rien dans l'arène.

**La mémoire étrangère n'est pas possédée** : on ne la libère pas avec un mot du
langage, on appelle l'allocateur qui l'a produite, dans `unsafe`.

```axle
@link(symbol = "free")
extern "C" fn c_free(p : ptr<i8>) : void;

unsafe { c_free(p); }     // un appel étranger explicite, pas un mot-clé `free`
```

### 8.5 Le tout ensemble

```axle
class Buffer {
    data : i32[];
    owner : Shared<Registry>;

    constructor(n : i32, owner : Shared<Registry>) {
        self.data = new i32[n];
        self.owner = owner;
    }

    drop() { … }                     // les champs possédés sont libérés par le teardown synthétisé

    pub fn fill(mut self, v : i32) : void {
        for (i of 0..self.data.length) { self.data[i] = v; }
    }
}

fn consume(own b : Buffer) : void { … }
fn inspect(b : Buffer) : i32 { return b.data.length; }

fn main() : i32 {
    let reg = share new Registry();

    let b = new Buffer(1024, reg);   // `reg` co-possédé dans le champ
    b.fill(7);                        // mut self, sur un `let` : la signature porte la permission
    inspect(b);                       // borrow

    let s = share b;                  // own → Shared, consomme `b`
    let u = unshare s;                  // unique → Buffer, sinon null et `s` relâché
    if (u != null) {
        drop u;                       // libère maintenant, destructeur compris
    }

    let a = share new i32[4096];      // Shared<i32[]>, éléments sans ressources
    // `a` se libère au scope exit ; `unshare a` pour reprendre le tableau.
    return 0;
}
```

### 8.6 Les règles, en six lignes

```axle
new T(…)       // alloue un possédé ; le tier est inféré
new T[n]       // alloue un buffer possédé
own p : T      // le callee devient propriétaire ; `own x` au site est un marqueur vérifié
share x        // own → Shared ; `share new T(…)` alloue directement partagé
unshare s      // Shared → own | null ; consomme le handle dans les deux cas
drop x         // libère maintenant, destructeur compris ; `free` et `malloc` n'existent plus
```

Le critère de cohérence : **aucun verbe ne cache une allocation, une copie ou
une libération**. `share new T(…)` est la seule fusion (une allocation, zéro
copie) et elle est visible dans le code.

---

## 9. La surface cible, en un fichier

Le contrat cohérent tient dans ce programme. Ce n'est pas encore du Axle
compilable — c'est la cible à valider avant d'écrire du code.

```axle
// ── propriété ────────────────────────────────────────────────
fn read(p : Point) -> i32                // lecture, le caller garde
fn shift(mut p : Point) -> void          // écriture visible chez le caller
fn take(own p : Point) -> void           // le caller perd
fn keep(c : Shared<Cache>)               // handle compté, co-possédé

// ── partage ──────────────────────────────────────────────────
let p = share new Cell(42)               // une allocation partagée
let q = share owned                      // own → Shared
let u = unshare s                          // Shared → own | null, consomme s
let w = downgrade s
let b = upgrade w
let a = share new i32[4096]              // tableau partagé

// ── palier et destruction ────────────────────────────────────
let x = new Point(3, 4)                 // inférence
let y = new heap Point(3, 4)            // forcé, vérifié
let z = new stack Point(3, 4)           // erreur s'il échappe
let buf = new i32[4096]                 // buffer possédé (plus de malloc)
arena { … }
drop buf                                // destructeur puis libération
// free/malloc ne sont plus des mots utilisateur

// ── égalité et absence ───────────────────────────────────────
if (a == b) { … }                       // structurel, même type
if (a is b) { … }                       // identité
let v = xs.get(10)                      // T | null
let r = read(p)                         // T ! IOException
panic("bug")                            // Never

// ── flux ─────────────────────────────────────────────────────
let level = if (lum > 0.5) { 7 } else { 3 }
outer: for (r of rows) { for (c of r.cells) { if (…) { break outer; } } }
for (c of s) { … }                      // char
for (i of r) { … }                      // range nommé

// ── déclaration ──────────────────────────────────────────────
enum Level(i8) : Area { Low, High }
type UserId = i64                       // alias transparent
newtype OrderId = i64                   // type nominal
const PAGE : i32 = 2 * 8
```

Le critère de réussite : chaque ligne ci-dessus doit être expliquée à un
développeur venu de TypeScript **sans ouvrir la documentation**, et produire le
même comportement quel que soit le reste du projet.

