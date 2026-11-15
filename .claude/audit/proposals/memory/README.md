# `memory/` — la propriété, au niveau des collections

| Fichier | Objet | Statut |
|---|---|---|
| [`owned-collections.md`](owned-collections.md) | `ArrayList<T>` / `HashMap<K,V>` / `HashSet<T>` gardent sainement un `Shared<U>`, jamais un élément de classe by-value ni un `own U` | **viable** — la moitié `Shared<U>` est dans l'arbre ; l'autre non. L'élément de classe by-value est refusé par `E0604`. Suivi ledger `§81` ; recoupe la proposition d'objets partagés `.claude/roadmap/object-sharing.md` |
| [`ownership-contract.md`](ownership-contract.md) | le contrat mémoire cible (propriété, partage, libération, palier) extrait de la revue d'API de novembre | **en partie livré** (`share` / `unshare` / `downgrade` / `upgrade`, `new T[n]`, `drop x;`) ; reste `new stack\|arena\|heap`, `arena { }`, `own x` au site d'appel (`§484`) |
| [`arena-placement.md`](arena-placement.md) | l'arène dès qu'elle est sûre : tableaux confinés, arguments prêtés, éléments à finaliser, enfants possédés d'un objet d'arène | **plan d'exécution** — suivi ledger `§668` à `§672` |

Le plan fixe la frontière de ce que le compilateur peut prouver pour une collection. C'est aussi ce
qui borne l'analyse de ressources de [`../resource-audit/`](../resource-audit/README.md) : un
élément de collection retenu sans preuve est une **fuite conservatrice**, donc la borne haute de la
mémoire retenue d'un corps qui l'utilise. Étendre la preuve rétrécit la plage.
