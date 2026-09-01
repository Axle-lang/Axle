# Lacunes de couverture de tests & architecture des fixtures

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : assurance non-régression — haute.

Deux constats sont fermés, dont le plus important. Le harness `compile_fail` **ne se
contente plus** de `is_err()` : un sample peut épingler le diagnostic exact par
`// EXPECT_ERROR: E0NNN`, et les deux harnesses (sema `tests/samples.rs` et CLI
`tests/integration/support.rs`) partagent la même sémantique, donc un refactor qui
garde le sample rouge mais bascule vers un autre code — la dérive « bon mur, mauvaise
porte » — rougit. Sans ça, tout le reste de ce rapport aurait mesuré une couverture
fictive. Côté passes, `return_widening` et `materialize_temps` ont leurs tests.

---

## 1. Les codes d'erreur sans programme défectueux

C'est le trou qui compte, et il ne se referme pas : le catalogue grandit à peu
près aussi vite que la couverture, donc le reste non épinglé ne bouge pas. Le
décompte exact se lit sur l'arbre plutôt qu'ici, où il rouillerait :

```sh
grep -o "E[0-9]\{4\}" crates/2-sema/axle_sema/src/error/code.rs | sort -u > /tmp/a
grep -rho "EXPECT_ERROR: *E[0-9]\{4\}" tests/samples/compile_fail | grep -o "E[0-9]\{4\}" | sort -u > /tmp/b
comm -23 /tmp/a /tmp/b
```

Le résidu réel de la famille **borrow/move** est `E0508` et `E0509` : deux codes
`axle_sema` vivants (`error/code.rs:137` pour E0509, factory
`error/msg/concurrency.rs:22`) sans aucun programme défectueux. Un check de sûreté
mémoire sans fixture est un check dont l'assouplissement involontaire ne rougirait
nulle part : ni le corpus `compile_pass` (qui ne le déclenche pas), ni les tests
unitaires (qui testent la mécanique, pas le verdict end-to-end). C'est exactement
l'inverse de ce que le corpus est censé garantir.

`E0502` / `E0503` / `E0507` ne relèvent pas de ce constat : ils vivent dans
`crates/0-base/axle_diagnostics/src/code.rs:68,69,73`, marqués `[RESERVED_FUTURE]`
avec leur motif (`:59-63`). Il n'y a pas de check à assouplir — leur absence de
fixture est voulue.

`E0022`–`E0025`, retirés avec le mot-clé `abstract`, ne demandent **ni** fixture
**ni** sortie du catalogue : ils portent désormais un statut `retired` de première
classe (`error/code.rs:65-68`, rendu dans `.claude/docs/errors/catalogue.md:60-63`,
vocabulaire `:24`). Le but — distinguer un code retiré d'un code vivant — est
atteint sans suppression, et supprimer les variantes casserait la stabilité de
l'orthographe filaire que `catalogue.md:24` préserve délibérément.

## 2. Le contrat des sous-dossiers de `tests/samples/` n'est écrit nulle part

`compile_fail` doit échouer **pour toujours** ; `pending_features` doit échouer
**aujourd'hui** et réussira plus tard. Un fixture mal classé — un vrai défaut rangé
dans `pending_features` — masque le défaut et personne ne le relira. Un `README.md`
par sous-dossier énonçant « tout `.axle` ici DOIT … » coûte quelques lignes et rend le
classement vérifiable.

## 3. Les tests inter-passes que le rapport mémoire appelle

Deux des trois sont toujours à écrire (le troisième, l'exhaustivité de
`signed_range_of`, est gardé par le compilateur depuis) :

- **escape ↔ ownership** : un `Borrowed`-param qui tente de stocker son référent doit
  être rejeté — le test verrouille le contrat *du point de vue d'escape*, qui le
  consomme sans le revérifier.
- **unicité du free** : aliasing single-owner (`let a = make(); let b = a;`) ⇒ un seul
  free émis.

Ces tests valent plus que des tests unitaires isolés : ils verrouillent les
**contrats entre passes**, là où les bugs mémoire naissent.
