# Sync photo archive

The first attempt fails on purpose, and the second one succeeds. The
script is `jobs/scripts/fail_once.sh` of the project.

## Prepare

- actions:
  - bash echo preparing the archive

## Sync

- actions:
  - bash ./fail_once.sh ./atama-sync-marker
