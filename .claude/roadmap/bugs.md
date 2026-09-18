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


### 103. Le receveur d'un getter fuit tant que le retour n'est pas prouvé frais 🟡

```axle
class Holder {
    buf : i8[];
    constructor() { self.buf = malloc<i8>(64); }
    pub fn field(self) : i8[] { return self.buf; }
}

fn viaHolder() : i8[] {
    let h : Holder = new Holder();
    return h.field();          // `h` et son tampon ne sont jamais libérés
}

fn main() : i32 {
    for (r of 0..3000) { let a : i8[] = viaHolder(); }
    return 0;                  // --alloc-stats : allocs=6000 frees=3000
}
```

Ce qui reste ouvert après la correction de l'usage-après-libération : rendre
une valeur empruntée à une locale que la fonction possède retient cette
locale, donc la fuit. `drop_insertion` ne peut pas faire mieux sans savoir si
`field()` rend une allocation **fraîche** ou un alias du receveur — et
`returns_fresh` ne le prouve pas ici, parce que `return self.buf` est
précisément un alias.

Les deux orthographes (`return h.field();` et `let d = h.field(); return d;`)
coûtent désormais la même chose, ce qui était le but ; le prix est ~80 octets
par appel sur le repro ci-dessus. Mesuré en écrivant un programme md5 :
`return hasher.finish()` perdait le bloc de 64 octets du hasher à chaque
`md5String`.

**Pour le fermer.** Au choix, à trancher dans
`.claude/docs/memory/ownership/escape-analysis.md` :
- prouver `returns_fresh` pour la forme « le résultat est une copie », ce qui
  lève la retenue partout où le getter copie au lieu d'aliaser ;
- ou refuser le programme : une fonction ne rend pas une valeur empruntée à
  une locale qu'elle libère (E0513 étendu au site du `return`), ce qui
  demande de distinguer d'abord les méthodes qui rendent du frais — sinon
  `return sb.toString()` tombe avec.

Garde : un `compile_pass` marqué pour `alloc_balanced`, rouge aujourd'hui sur
ce programme.

---

