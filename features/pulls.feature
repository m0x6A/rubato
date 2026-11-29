Feature: Pull requests
  Each map repository's open pull requests and issues, a pull request's view, and merging it as
  yourself (issue #82, ADR 0033, ADR 0034).

  @pulls.listed-per-repo
  Scenario: A repository lists its open pull requests and issues
    When a person opens Repos and opens a repository
    Then its open pull requests are listed with their checks
    And its open issues are listed without their bodies

  @pulls.view
  Scenario: A pull request opens with its description, checks, reviews and files
    When a person opens a pull request from the list
    Then it shows in a view of its own, with its address
    And its description shows as text, with its checks, the team's reviews and its changed files
    And a link leads to its diff on GitHub

  @pulls.merge-as-yourself
  Scenario: A person merges a pull request as themselves
    Given a pull request that is open, green, mergeable and has no unapproved plan
    When the person picks a method the repository allows and presses Merge
    Then GitHub merges it at the head they saw and records them as the merger

  @pulls.merge-refused-says-why
  Scenario: Merge is off, with the reason, when Rubato would refuse it
    Given a pull request that is a draft, red, conflicting, or whose plan is not approved at its head
    Then Merge is off and says why

  @pulls.page-from-issue
  Scenario: An issue's pull request reads on a page of its own, its description as a document
    Given an issue with a pull request whose description has headings, a list and a table
    When a person chooses Pull request on the issue
    Then the pull request takes the window, and the map and its panel do not show
    And the description is rendered as Markdown, with any HTML in it shown as text
    When they go back
    Then the issue shows again beside the map
