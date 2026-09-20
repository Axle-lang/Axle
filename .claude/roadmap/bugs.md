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

### 110. Un compte d'allocation négatif constant sort en erreur interne 🟡

```axle
fn main() : i32 {
    let a : i16[] = malloc<i16>(-5);   // ni diagnostic, ni garde
    return 0;
}
```

```
error[CODEGEN]: Internal codegen error: malloc_array: constant header + count * sizeof(elem) byte size overflows u64
```

`array_total_bytes` (`crates/3-codegen/axle_codegen/src/hir_codegen/mem/array_size.rs`)
multiplie le compte par la taille d'élément dans `u64`, en supposant que le
compte constant qui l'atteint est positif. L'hypothèse est écrite juste
au-dessus : « a *constant* count reaching here is sema-proven non-negative (a
negative literal carries the runtime guard, which aborts ahead of this) ». La
seconde moitié est fausse. Un littéral négatif passe le pliage constant, le
`as i64` du site d'appel le laisse négatif, et `zero_extended()` en fait
`18446744073709545728` — le `checked_mul` puis le `checked_add` débordent, et
`internal_err` remonte une erreur interne là où l'utilisateur attend un
diagnostic avec un `Span`.

Ce n'est pas qu'une question de message. Rien, sur ce chemin, n'estampille le
compte : ni sema (aucun fait « ce compte est positif »), ni codegen (qui ne
garde que le cas `None`, c'est-à-dire le compte dynamique). Le compte constant
négatif est donc invérifié de bout en bout — et la formule qui décide de la
taille du bloc est la seule barrière, par accident.

Reproduit sans classe ni champ, donc orthogonal au pliage `field_len`. Forme
non littérale également : `(A * B) as i64` avec `A`, `B` des `const i16` dont
le produit dépasse `i16` — le pliage constant replie l'`i16` avec sa propre
largeur, rend `-5888`, et le même `checked_add` déborde.

**Pour le fermer** : que le compte porte un fait. Deux moitiés, dans l'ordre du
pipeline — sema stampe sur le nœud d'allocation la plage du compte
(`Interval` sur `count`), et le refus tombe sur la plage : un compte dont la
borne haute est négative est une erreur sema avec un `Span`, pas une erreur
interne. Le cas « inconnu » (compte dynamique) garde la garde runtime qui
existe déjà. Si le fait n'est pas stampable, l'autre bout est un
`internal_err` qui *dit* ce qu'il a reçu — au minimum, cesser d'affirmer dans
le commentaire une garde que le code n'émet pas.

Garde : un `compile_fail` sur `malloc<i16>(-5)` ne suffit pas — l'erreur interne
fait aussi échouer la compilation. Il faut un test qui lit le *diagnostic*
(catégorie, code, présence d'un `Span`), sur les deux formes : le littéral
négatif et le produit de `const` replié en négatif.

---

### 109. Un transfert que rien ne relit libère deux fois 🟡

```axle
class Holder {
    pub(file) buf : i8[];

    constructor(n : i64) { self.buf = malloc<i8>(n); }
}

class Wrapper {
    pub(file) w : i8[];

    constructor(b : i8[]) { self.w = b; }
}

fn main() : i32 {
    let h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);   // `h.buf` part chez `w`
    return 0;                                // les deux teardowns libèrent le bloc
}
```

Le transfert est celui que le treillis refuse déjà — `h.buf` cédé, puis relu —
mais ici rien ne le relit : la marche d'ownership charge `h` et aucun diagnostic
ne part, parce que le diagnostic vit sur la **lecture** qui suit. La faute, elle,
est au teardown : `h` libère encore un bloc que `w` possède.

**Pour le fermer** : la faute n'est pas la lecture, c'est le transfert, et elle se
dit au site du store (ou de l'allocation dont le constructeur a été splicé) — un
code neuf dans la famille E05xx, ou une face de E0501 qui nomme le lieu vidé
plutôt que la lecture qui suit. C'est une décision de catalogue avant d'être une
décision de code : E0502 / E0503 / E0507 sont réservés.

**La même marche a une imprécision à l'autre bout** : le transfert est chargé au
binding **racine**, pas au champ, donc un objet re-rempli champ par champ
(`h.buf = malloc<i8>(8)` après le déplacement) reste chargé et une lecture
légitime est refusée. Modéliser la vivacité du champ — `(binding, field)` dans
l'état, effacé par l'écriture du champ — ferme les deux.

Garde : le programme ci-dessus, refusé ; et en `compile_pass`, le même transfert
suivi d'une réaffectation du champ, accepté.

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

**C'est requis, et cette entrée disait le contraire.** Elle proposait de séparer
le verdict par arête : un `finally` ne vaudrait `Caught::Anything` que pour le
`throw`, la liste rejouée d'un **site d'appel** passant « après
`emit_finallies_above_depth` ». C'est faux, et c'est mesuré. La liste rejouée
d'un site d'appel part sur l'arête qui **entre** dans la chaîne de dispatch, et
le `finally` du `try` qu'on quitte s'exécute dans le bloc de rethrow où cette
chaîne se termine — donc après elle. Seuls les `finally` des constructions
*à l'intérieur* de la portée visée sont émis plus tôt, par le routage lui-même.
Verdict relâché pour l'arête d'appel, le tampon du repro est libéré sous le
`finally`, qui relit des pages démappées — violation d'accès, mesuré, sur un
tampon de tier mmap.

**Pour le fermer** : une libération qui court *après* le `finally`, sur le
chemin où l'exception quitte la fonction. Le bloc de rethrow est partagé par
tous les sites du corps du `try`, donc il ne peut pas porter une liste par site :
la libération doit être atteignable site par site, ce qui demande une autre
forme d'arête de déroulement que celle que codegen émet aujourd'hui — une
continuation par site, ou un modèle de landing pad.

Garde : `unwind_floor_reach::test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts`
épingle le `0` avec un tampon **mmap** : un plancher qui bouge fait faulter le
`finally` au lieu de relire silencieusement de la mémoire libérée. Rouge mesuré
sous la correction que cette entrée proposait.

---

### 103. Une sortie retient les opérandes d'un appel dont le résultat peut les atteindre 🟡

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

Une sortie retient l'opérande d'un appel sauf quand une propriété du **résultat**
prouve qu'il n'atteint le stockage d'aucun d'eux : un scalaire, un `Unit`, ou une
`string` qu'un producteur prouvé (`OwnedStringProducers`) vient d'allouer. Tout le
reste les retient — `i8[]`, un objet possédé, un `Shared<U>`, un `T | null`, un
pointeur brut, une `string` non prouvée — et un receveur est un opérande comme un
autre : `h` est retenu, et la rétention est une fuite (~80 octets par appel ;
mesuré en écrivant un md5, où `return hasher.finish()` perdait le bloc du hasher à
chaque appel).

**Pourquoi les deux verdicts de l'appelé ne suffisent pas.** La preuve de
fraîcheur a été essayée et retirée : `ReturnedStorage` répond « le résultat
*est*-il le stockage de cet opérande » ; elle ne répond pas « le résultat
survit-il à la libération de cet opérande ». Le receveur est précisément
l'endroit où les deux divergent :

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` fabrique un flux frais — verdict `FreshAlloc`, le résultat
n'est pas `sock`. Élaguer `sock` sur ce motif ferme la socket à la sortie, et
le `Wire` lit un descripteur fermé : `IOException` dans un programme qui n'en
avait pas (`net/http_loopback_pipelined_two_messages.axle`, intermittent).

Et la convention d'argument — « un paramètre emprunté ne peut pas être le
retour », puisque E0513 le refuse — dit qui possède la valeur passée, jamais où
vivent les octets qui reviennent : `fn firstOf(l : ArrayList<string>) : string
{ return l.get(0) ?? ""; }` rend un élément que `l` détient encore. La sortie le
retient donc désormais : fuite, là où l'élaguer libérait la charge utile sous le
lecteur.

**Pour le fermer.** Il faut un fait de **dépendance** — ce dont le résultat est
fait — que rien ne calcule aujourd'hui. Un `rawHandle()` le viole sans rien
aliaser. Les deux pistes : le déduire (un constructeur dont aucun argument ne
vient du receveur), ou le déclarer sur la signature. À trancher dans
`.claude/docs/memory/ownership/escape-analysis.md`.

Gardes : `tests/samples/compile_pass/ownership/returned_element_of_a_borrowed_container_outlives_the_call.axle`
épingle la moitié que la sortie doit tenir (le conteneur reste vivant), et un
`compile_pass` marqué `ALLOC_BALANCED` sur le repro ci-dessus reste rouge.

---

