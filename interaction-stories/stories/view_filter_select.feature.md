# Feature: View Filter Selection & Commit

**Priority**: P2

## Background
* Given merida is attached to an idle session

## Scenario: Navigate and select view filter
* When I press Ctrl-P
* And I press Down
* And I press Enter
* Then the list_item "UserOnly" in list "vp-results" exists within 2s
* And no group "view-picker" is visible
