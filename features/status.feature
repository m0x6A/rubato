Feature: Status
  One page of what is failing and where each piece of work is: every open issue with its pull
  requests and the GitHub Actions runs at each head, down to the job and step (issue #373,
  ADR 0091). A page of its own, beside the map and not inside its panel (issue #378).

  @status.page-of-its-own
  Scenario: Status is a page of its own, entered from the top bar
    When a person chooses Status in the top bar
    Then Status takes the whole window as a table, and the map and its panel do not show
    And the panel has no Status entry
    When they choose Map in the top bar
    Then the map shows again with the view they left

  @status.failed-step-first
  Scenario: A failed workflow run is first and names the step it failed at
    Given a pull request whose workflow run failed
    When a person opens Status
    Then its row is first and marked failed
    And it names the workflow, the job and the step that failed, with a link to the job on GitHub
    And the Status entry counts the rows that have failed

  @status.running-step
  Scenario: A running workflow run says which step it is on
    Given a pull request whose workflow run is in progress
    When a person opens Status
    Then its row names the job and the step it is on, as "step n of m"
    And it says how old that reading is

  @status.issue-without-pull
  Scenario: Issues with no pull request fold behind one line
    Given an open issue with no pull request
    When a person opens Status
    Then one line counts the issues with no pull request
    And opening it lists that issue with its progress state

  @status.steps-not-readable
  Scenario: Without Actions read the view shows check names and says why there are no steps
    Given the GitHub App may not read Actions
    When a person opens Status
    Then a failed pull request names the check that failed, with no step
    And the view says once that steps are not readable

  @status.opens-issue-and-pull
  Scenario: A row opens its issue and its pull request, and both come back to Status
    When a person opens the issue of a row, and then goes back
    Then Status shows again
    When they open the pull request of a row
    Then it shows as a page of its own, and the Status entry stays active
    When they go back
    Then Status shows again
