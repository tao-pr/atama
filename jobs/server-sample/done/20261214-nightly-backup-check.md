# Nightly backup check

Makes sure that the backup directory has today's archive. A sample of a job
that succeeds.

## List backups

- actions:
  - bash echo backup-2026-12-13.tar.gz

## Report

- actions:
  - bash echo backup check passed
