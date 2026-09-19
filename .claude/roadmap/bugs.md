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

### 107. Une exception qu'aucune clause n'attrape laisse fuir les locaux d'avant le `try` 🟢

```axle
fn boom() : void ! IllegalStateException { throw IllegalStateException("boom"); }

fn inner() : i32 ! IllegalStateException {
    let a : i8[] = malloc<i8>(32);
    try {
        boom();                                  // aucune clause ne l'accepte
    } catch e : IndexOutOfBoundsException {
        return 1;
    }
    return 0;
}
```

`--alloc-stats` sur ce programme : `allocs=2 frees=0` — les 32 octets de `a` ne
sont rendus sur aucun chemin. Un `throw` écrit directement ne produit pas la
forme : sema exige alors que la classe soit attrapée ou déclarée. C'est l'appel
qui la produit, parce que le site d'appel ne nomme pas la classe levée.

`drop_insertion` borne les libérations d'un `throw` au **plancher du `try`
englobant** (`walker_ops::unwind_floor`), sur la prémisse « une exception levée
dans un corps de `try` est attrapée dans cette frame » : ce qui a été déclaré
avant le `try`, le `catch` le lit encore, donc le libérer là était un
use-after-free. La prémisse ne tient que si une clause accepte la classe levée.
Quand aucune ne l'accepte, l'exception quitte la frame par la chaîne de
dispatch, et `a` n'est libéré nulle part.

C'est une **fuite, jamais une libération fautive** — le sens dans lequel cette
passe se trompe partout ailleurs — et elle remplace un use-after-free que le
plancher a fermé. Elle n'est donc pas une régression : elle est ce que la
correction coûte tant que le plancher ignore ce que les clauses acceptent.

**Pour le fermer** : le plancher doit être la question « ce `try` peut-il
attraper ce que ce site peut lever », pas « y a-t-il un `try` ». Les deux faits
existent déjà — `subclass_closure` donne l'ensemble des descendants qu'une
clause accepte, et le `throws` déclaré du callee dit ce qu'un appel peut lever
(`HirThrowStmt::thrown_class` pour un `throw` écrit, que sema exige déjà
attrapé ou déclaré). Un site dont aucune classe levable n'est dans la fermeture
des clauses du `try` le plus proche prend le plancher du `try` d'au-dessus,
récursivement, et `0` s'il n'en reste aucun. Un site dont **une seule** classe
y tombe garde le plancher du `try` : la sortie de frame est alors l'autre
chemin, et c'est la fuite qui reste, jamais une libération de trop.

Garde : le programme ci-dessus marqué `ALLOC_BALANCED`, plus sa variante où la
clause accepte bien la classe — celle-là doit rester à zéro libération avant le
`catch`, sinon la correction a rouvert l'use-after-free.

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

