# Fetch weather report

Downloads a weather report. A sample of a job that fails: its second task
reads a file that does not exist.

## Prepare

- actions:
  - bash echo preparing

## Download

- actions:
  - read_file ./missing-weather-report.json
