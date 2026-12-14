# Ghostpost

- Use `/ship <outcome or CRO-number>` in OMP for the Linear → tested PR → CodeRabbit loop. `/ship --local <outcome>` stops with verified, uncommitted edits. The single workflow lives in `skill://ship`. Ordinary coding requests do not authorize tracker writes, commits, pushes or deployments.
- From a fresh clone, run `./scripts/install-git-hooks.sh` once unless another hook manager owns `core.hooksPath`. The hook selects checks from staged paths and never formats, stages, or pushes. It checks the working files; keep unrelated work separate.
- `./scripts/check.sh app` uses npm (Expo), `landing` uses Bun (Astro/Worker), and `backend` and `evals` use separate Cargo manifests. Changes to `app/assets/` affect both web builds. A backend API change also needs its client contract checked.
- Prefer a focused end-to-end journey with repeatable, private evidence. Test actual mobile and desktop UI when affected; a phone viewport is not native-device proof. Use only local databases, test accounts and development services. Keep `.env` files, sessions and QA captures out of commits and PRs.
- Commit only owned changes, using Conventional Commits. Target `master` via PR. Landing deploys from `master`; don't merge or deploy as part of `/ship`.
