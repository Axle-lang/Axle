:rocket: **Axle v0.10.1 — le contrat que la bibliothèque devait à ses appelants**

> **:lock: `@checked` disparaît**, et c'est la release où le compilateur tient la stdlib au contrat d'erreur qu'il impose à tout le reste. Elle marquait une racine d'exception comme réellement vérifiée — donc les autres ne l'étaient pas. La stdlib était compilée sous la moitié lâche : un nom non résolu s'y dégradait en un type sans identité de classe, que le contrôle des `throws` sautait ensuite.
> 
> **:arrows_counterclockwise: La même règle échouait dans l'autre sens.** Aucune classe utilisateur ne pouvait implémenter `InputStream` ni `Closeable` : déclarer exactement le `! IOException` du trait était refusé. Les noms du contrat ne survivaient pas au blob de métadonnées, et un contrat illisible se lisait comme un contrat qui ne permet rien. Rien n'était rouge : un contrat perdu refuse tout, ce qui ressemble exactement à un contrôle qui marche.
> 
> **:sparkles: `match` compare du texte** — scrutinee `string` ou `char`, alternatives `|`, `const` en motif, intervalles de `char`. Et `byteAt(i)` lit un octet quand `length` compte des caractères : `byteLength` est la borne qui manquait.
> 
> **:bug: Correctifs.** Une classe d'un module stdlib est lue correctement dans le suivant : son nœud de métadonnée portait un index minté par compilation, donc après fusion deux classes homonymes n'en faisaient qu'une — au-dessus de `-O1`, deux accès sans rapport passaient pour le même type. `axle fmt` ne casse plus un fichier portant un type fonction, et `async fn` marche en méthode de classe.

```rust
match verbe {
    "GET" | "HEAD" => lire(),
    _              => refuser(),
}
let n : i64 = s.byteLength;
```

**:boom: Ruptures.** `@checked` retiré. Une implémentation de trait ne lève plus hors de son contrat. Un `const string` en position de motif compare au lieu de lier. Les bornes d'un intervalle doivent être de même nature : `'a'..9` mêle un caractère et un entier.
