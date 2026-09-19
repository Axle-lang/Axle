# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

### 0.0. Kernel L0 / couche de faits partagés — résidus ouverts

Ce qui survit de la refonte « mécanique générique en couche L0 » :

- **Un `T[]` de frame de coroutine fuit encore à l'annulation** 🟢 — le
  descripteur de teardown (`HirFunction::async_frame_drops`) couvre les trois
  formes dont le runtime sait libérer une seule valeur : `string`, `Shared<T>`,
  objet possédé. Un champ `T[]` n'y entre pas, parce que son tampon porte un
  en-tête `[capacity|length]` qu'aucune des trois primitives ne connaît —
  `release_nulling::released_field` ne reconnaît pas sa libération. C'est une
  fuite, jamais une libération fautive.

  Pour le fermer : une quatrième forme portant l'offset de l'en-tête et la
  disposition par élément (`ArrayElementCleanup`), ce qui revient à faire
  traverser au runtime la même marche par slot que `lower_free_array` émet.
  Garde : un `T[]` vivant à travers une suspension, la future annulée, RSS
  mesuré sur un gradient de nombre d'annulations — le compteur `--alloc-stats`
  ne voit pas les `free` du runtime, qui n'est pas dans le module que la
  redirection réécrit.

---

### 106. Un champ rempli avec un emprunt est libéré par le destructeur 🟠

```axle
class Wrapper {
    pub(file) w : i8[];
    constructor(b : i8[]) { self.w = b; }
}

fn main() : i32 {
    let mine : i8[] = malloc<i8>(32);
    mine[0] = 7;
    {
        let w : Wrapper = new Wrapper(mine);
        if (w.w[0] != 7) { return 1; }
    }
    let other : i8[] = malloc<i8>(32);   // recycle le bloc de `mine`
    other[0] = 9;
    if (mine[0] != 7) { return 2; }      // rend 2
    return 0;
}
```

`hir_builder::synth_dtor::field_cleanup` classe tout champ `T[]` en
`SlotOwnership::Owned`, sur l'argument qu'un champ n'est rempli que par une
valeur `own` / `new` — « un emprunt est E0513 ». La prémisse est fausse :
E0513 refuse de **rendre** un paramètre emprunté, pas d'en stocker un dans un
champ. Le constructeur ci-dessus passe, et le destructeur synthétisé de
`Wrapper` libère un tampon que `Wrapper` n'a jamais possédé.

Aucun `unsafe`, aucun diagnostic, mauvaise réponse. La forme se compose : avec
un appel entre les deux, elle rend au caller un pointeur déjà libéré —

```axle
fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }
fn outer(x : Wrapper) : i8[]    { return x.w; }
fn make() : i8[] { let h : Holder = new Holder(); return outer(inner(h)); }
```

**Pour le fermer** : la propriété d'un champ doit être *dérivée*, pas affirmée
— le résumé interprocédural « ce callee prend possession de l'argument » que
[`refactor.md`](refactor.md) nomme déjà pour la face « éléments » de la même
preuve. En attendant, refuser le stockage d'un emprunt dans un champ (E0513
étendu au site du `self.f = …`) rendrait le programme illégal plutôt que faux.

Garde : les deux programmes ci-dessus en `compile_pass`, `EXPECTED_EXIT: 0`.

---

### 108. Un handle dont l'index sort en `i64` garde sa place de registre 🟢

```axle
fn ask(sock : Socket, path : string) : Wire ! IOException {
    let inp : SocketInputStream = sock.getInputStream();
    return new Wire(inp.rawHandle(), false);   // l'index survit à `inp`
}
```

`rawHandle()` rend l'index du registre comme un `i64`, et rien dans le HIR ne
suit un nombre : le `Wire` le lit après la sortie de `ask`. `drop_insertion`
retire donc la libération de `inp` (`Withheld::HandleIndexEscaped`) — la rendre
à cet endroit, c'est ce que le lecteur relit ensuite, et un index recyclé fait
reconstruire deux fois la même `Box` (SIGSEGV, mesuré sur
`net/http_loopback_pipelined_two_messages.axle`).

Le prix est une place de registre par flux, jamais rendue. `std/net/httpxchg`
construit deux `Wire` par échange, donc deux places par requête servie — c'est
le comportement d'avant l'auto-fermeture, pas une régression, mais c'est une
fuite que le reste de la passe sait maintenant éviter.

**Pour le fermer** : que le `Wire` *porte* la propriété au lieu de porter un
nombre. Deux formes possibles — un `Wire` qui prend le flux lui-même (`own
SocketInputStream`) et devient le nom que la passe suit, ou un `i64` typé dont
la construction est un transfert que `moved_out` reconnaît. La première est la
moins coûteuse : elle n'ajoute aucun fait, elle rend un nom à une valeur qui en
avait perdu un.

Garde : `handle_release_hir::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
compte les libérations de `ask` — une, pas deux, pas zéro. Une correction qui
rend la place au bon moment doit faire passer ce compte à deux et rester verte
sur l'échantillon réseau.

---

### 103. Le receveur d'une méthode est retenu, faute d'un fait d'indépendance 🟡

```axle
class Holder {
    buf : i8[];
    constructor() { self.buf = malloc<i8>(64); }
    pub fn field(self) : i8[] { return self.buf; }
}

fn viaHolder() : i8[] {
    let h : Holder = new Holder();
    return h.field();
}

fn main() : i32 {
    for (r of 0..3000) { let a : i8[] = viaHolder(); }
    return 0;                  // --alloc-stats : allocs=3000 frees=0
}
```

Une sortie ne libère jamais le receveur d'un appel de méthode : elle retient
`h`, et la rétention est une fuite (~80 octets par appel ; mesuré en écrivant
un md5, où `return hasher.finish()` perdait le bloc du hasher à chaque appel).

**Pourquoi la preuve de fraîcheur ne suffit pas.** Elle a été essayée et
retirée. `ReturnedStorage` répond « le résultat *est*-il le stockage de cet
opérande » ; elle ne répond pas « le résultat survit-il à la libération de cet
opérande ». Le receveur est précisément l'endroit où les deux divergent :

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` fabrique un flux frais — verdict `FreshAlloc`, le résultat
n'est pas `sock`. Élaguer `sock` sur ce motif ferme la socket à la sortie, et
le `Wire` lit un descripteur fermé : `IOException` dans un programme qui n'en
avait pas (`net/http_loopback_pipelined_two_messages.axle`, intermittent).

**Pour le fermer.** Il faut un fait d'**indépendance** — « le résultat ne
dépend d'aucun état de cet opérande » — que rien ne calcule aujourd'hui. Un
`rawHandle()` le viole sans rien aliaser. Les deux pistes : le déduire (un
constructeur dont aucun argument ne vient du receveur), ou le déclarer sur la
signature. À trancher dans
`.claude/docs/memory/ownership/escape-analysis.md`.

Garde : un `compile_pass` marqué `ALLOC_BALANCED` sur le repro ci-dessus,
rouge aujourd'hui.

---

