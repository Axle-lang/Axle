# Revue exceptions / unwind / teardown async — `codegen` + `sema`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction (sûreté mémoire sur chemin d'erreur) — haute.
> Aucun bug actif n'était prouvé : ce rapport **cartographie des invariants porteurs**
> et ce qui les vérifie.

Le modèle est inchangé : polling, pas `invoke`/`landingpad`. Un `throw` écrit
`(ptr, class_id)` dans des thread-locals et lève un flag ; chaque appel utilisateur
est suivi d'un poll `axle_has_exception`, sauf quand l'appelé est prouvé `nounwind`.

Le deuxième invariant a gagné ses gardes depuis la campagne : les cleanups d'unwind
sont stampés par site d'appel (`call_site_unwind_cleanups`, portés sur le nœud par
`hir_shared::unwind_sites`) et le corpus a le sample qui les observe à l'exécution
(`compile_pass/exceptions/l3d_unwind_cleanup_releases_owned_local.axle`). Reste la
fragilité connue de la table keyée par `HirNodeId` — une entrée ne suit pas un
sous-arbre cloné — inscrite au ledger vivant (`remaining.md` §16.6).

---

## Invariant A — « tout appel pouvant throw est suivi d'un poll »

C'est le plus insidieux, parce que sa violation est **muette** : si `may_throw` produit
un faux négatif, codegen n'insère pas le poll, et l'exception levée par cet appel n'est
jamais récupérée — le `catch` ne s'exécute pas, sans le moindre diagnostic.

La polarité est le cœur du problème : un verdict `may_throw` absent ou `false` fait
**sauter** le poll. L'analyse doit donc être conservatrice par construction — cible
inconnue, appel indirect, dispatch de trait, `native fn` non annotée, fonction pas
encore atteinte par le point fixe : tout doute vaut `true`. Le ledger vivant porte le
constat sous sa forme actionnable (`remaining.md`, `CONTRACT_EFFECTS_MAY_THROW` F3) :
il faut **assert que `may_throw` a tourné** avant codegen, sinon une analyse non
exécutée se lit exactement comme une analyse qui a conclu « ne throw pas ».

Ce qui manque en tests : un throw traversant un dispatch de trait, et un throw depuis
une `native fn`, tous deux attrapés par un `catch` — les deux formes où le point fixe
peut perdre l'arête.

## Invariant C — le teardown de coroutine ne couvre que les chaînes

Un `async fn` devient une machine à états dont les locaux vivants à travers un `await`
deviennent des champs de frame. Le teardown en libère les `AxleString` — et **seulement**
elles. Un objet possédé, un `Shared<T>` ou un `T[]` encore vivant au moment d'une
annulation fuit : `axle_future_cancel` ne sait pas les libérer.

Le sujet est ouvert au ledger vivant (`remaining.md` §0.0, « Async mid-suspend cancel
leaks a heap-owned frame field ») ; ce qui appartient à ce rapport est la **forme du
test** qui manque, et qui est plus subtile qu'un test de fuite : une annulation au
milieu d'une machine ne doit libérer que les champs **déjà initialisés à l'état
courant**. Un teardown qui libère tout indistinctement échange une fuite contre un free
de champ non initialisé — un crash au lieu d'un octet perdu.

L'ordre de phase dont tout cela dépend (`ffi_string_ownership` **avant**
`async_lowering`, sinon le matcher ne voit plus la forme `let x = <native call>` et
plus aucun owned-string async n'est stampé) est documenté aux deux endroits, mais
n'est pas *asserté* à l'entrée d'`async_lowering::run`.
