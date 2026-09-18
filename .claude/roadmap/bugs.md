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

