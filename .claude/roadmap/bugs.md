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

### 106. Un tampon cédé à un objet est relu après, sans un mot 🟠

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

Aucun `unsafe`, aucun diagnostic, mauvaise réponse. Au HIR : `stack_dtor(w)`
libère le tampon de `mine` à la fin du bloc, et `main` le relit après. Une
seule libération, donc aucun double free pour faire du bruit — le programme
rend 0 tant que l'allocateur ne recycle pas le bloc.

**Ce n'est pas un champ mal classé.** L'entrée disait que
`synth_dtor::field_cleanup` affirme à tort `SlotOwnership::Owned` parce que
« un emprunt est E0513 ». La prémisse est bien fausse — E0513 refuse de
**rendre** un paramètre emprunté, pas d'en stocker un, et son garde
`borrow_escape::is_escapable_ref` exclut `Array` explicitement — mais la
conclusion ne suit pas : `OwnershipFacts::store_away` dérive déjà du corps
qu'un paramètre garé dans un champ **est retenu**, et `retains_arg` /
`ctor_retains_arg` le lisent avant la convention. Le transfert est voulu, et
`memory/array_argument_parked_through_a_factory.axle` le garde. Démoter le
champ casse quatre échantillons `ALLOC_BALANCED` (mesuré).

**Ce qui manque est le use-after-move.** `mine` est cédé à `w`, puis relu. Le
treillis d'ownership a l'état qu'il faut (`Consumed`, E0501) et ne le pose
jamais ici : `apply_call_consume` ne consomme que sur `OwnershipKind::Owned` ou
`ContainerMove::Consumes`, les quatre formes d'allocation ne consomment rien du
tout, et un `obj.f = local` ne touche pas au treillis.

**Pour le fermer**, et pourquoi c'est plus dur que ça en a l'air : brancher la
consommation sur `store_away` ne marche pas. Cette table répond « ça survit à
l'appel », pas « ça consomme », et un champ `Shared<T>` survit aussi sans être
un transfert — essayé, 100+ faux positifs E0501 sur le corpus (`new shared
Node(1, ctr)`). C'est la distinction de [§103](#103-le-receveur-dune-méthode-est-retenu-faute-dun-fait-dindépendance-) une
couche plus bas. Il faut un résumé qui dise *comment* le callee garde
l'argument — possession exclusive contre co-propriété — soit le même résumé
interprocédural que [`refactor.md`](refactor.md) nomme pour la face
« éléments ».

Garde : les deux programmes ci-dessus en `compile_fail`, E0501 — la forme
directe et la composée. Le premier est déjà refusé dès que les allocations
consomment ; la seconde passe l'argument par `h.buf`, une lecture de champ, et
demande la même preuve une indirection plus loin.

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

### 107. Un `finally` retient ce que le `try` a reçu, même pour une classe qu'aucune clause n'accepte 🟢

```axle
fn boom() : void ! Bang { throw Bang("raised"); }

fn escapes() : i32 ! Bang {
    let buf : i8[] = malloc<i8>(32);
    try {
        boom();                      // aucune clause ne l'accepte
    } catch e : Other {
        return 0;
    } finally {
        buf[1] = buf[0];             // relit `buf` en sortant
    }
    return buf[1] as i32;
}
```

`--alloc-stats` : `frees=0`. Le plancher d'un site levant est désormais le
`try` le plus proche **qui accepte ce que le site lève**
(`drop_insertion::unwind_reach`), sauf qu'un `try` portant un `finally` reçoit
tout : le `finally` s'exécute en sortant et peut relire ce qui est sous le
plancher.

**C'est volontaire, et c'est trop large.** Les libérations d'un `throw` écrit
sont des statements posés avant lui, donc avant le `finally` — les relâcher
donnerait au `finally` de la mémoire libérée. Mais codegen rejoue la liste
stampée d'un **site d'appel** *après* `emit_finallies_above_depth` : sur cette
arête-là, un `finally` n'est pas une raison de garder le plancher.

**Pour le fermer** : séparer le verdict par arête. `TryFrame::receives` répond
aujourd'hui une fois pour les deux ; il lui faut savoir si l'appelant est
`emit_throw_exit_decs` (les statements, avant le `finally`) ou
`active_unwind_decs` (la liste rejouée, après). Un `finally` ne vaut
`Caught::Anything` que pour le premier.

Garde : `unwind_floor_reach::test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts`
épingle le `0` et dit à quelle condition il doit devenir `1` — pour l'arête,
pas pour le `throw`, sinon le `finally` relit un tampon libéré.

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

