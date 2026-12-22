# Tasks - Bouton bleu de mise à jour

```mermaid
flowchart LR
    t1["T1 update.rs"] --> t2["T2 Barre"]
    t1 --> t3["T3 Fenêtre"]
    t4["T4 Clés dans Assistant"] --> t5["T5 Documents"]
    t2 --> t5
    t3 --> t5
    t5 --> t6["T6 Vraie mise à jour"]
```

- [x] **T1** - `src/update.rs` : chercher, télécharger, vérifier, installer (AC-1.2, AC-1.3, AC-2.1, AC-2.3, AC-2.4)
- [x] **T2** - Barre : point bleu, ligne du menu, attente (AC-1.1, AC-2.2)
- [x] **T3** - Fenêtre : bouton bleu, interrupteur (AC-1.1, AC-3.1)
- [x] **T4** - Clés API dans Réglages → Assistant (AC-4.1, AC-4.2)
- [x] **T5** - READMEs, `SECURITY.md`, journal des versions, architecture (AC-3.2)
- [x] **T6** - Mettre à jour une copie 0.1.0 vers la 0.1.1 publiée (AC-2.1)

## Recette, 2026-12-22

| Critère | Résultat | Preuve |
|---|---|---|
| AC-1.1 | réussi | une copie 0.1.0 a vu la 0.1.1 publiée ; captures de la fenêtre et de la barre |
| AC-1.2 | réussi | test `only_a_newer_version_is_offered` |
| AC-1.3 | relu, pas essayé hors ligne | l'erreur va dans le Diagnostic, nouvel essai une heure après |
| AC-2.1 | réussi | copie passée de 0.1.0 à 0.1.1, programme identique à celui publié, réglages gardés |
| AC-2.2 | réussi pour une saisie en cours | a attendu, puis relancé au second clic ; dictée et réponse : code relu, pas essayé |
| AC-2.3 | réussi | SHA-256 faux refusé (test réseau) ; programme verrouillé : l'ancienne version repart et le dit. Coupure : pas essayée |
| AC-2.4 | réussi | sans `install.ps1` à côté, aucun bouton |
| AC-3.1 | réussi | recherche coupée : aucune connexion à GitHub |
| AC-3.2 | réussi | READMEs, `SECURITY.md`, journal des versions |
| AC-4.1 | affichage réussi | enregistrement d'une vraie clé : à faire par Kévin |
| AC-4.2 | relu | même contrôle que dans Voix, déjà testé |
