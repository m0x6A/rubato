Feature: Issues
  GitHub is the source: Rubato lists the issues that are open there, and keeps the finished ones
  where a person can ask for them.

  @issues.open-only
  Scenario: An issue closed on GitHub leaves the default lists
    Given a tracked issue with a plan
    When the issue is closed on GitHub without a merged pull request
    Then the issue is not in the Issues list, and the Issues count does not include it
    And its plan is not among the proposed or open plans
    And the map shows it on no part

  @issues.done-view
  Scenario: Finished issues are listed under Done
    Given an issue closed on GitHub and an issue whose pull request merged
    When a person switches the Issues list to Done
    Then both are listed, the closed one marked closed
    And a finished issue's detail offers nothing that starts work

  @issues.listed-once
  Scenario: An issue with a plan but no pin is listed once
    Given an open issue nobody pinned, whose plan Rubato found by its branch
    When a person opens Issues
    Then the issue is listed with the tracked issues as not pinned
    And Not pinned does not list it a second time
    And its repository counts it once

  @issues.three-lists
  Scenario: The issue list is three lists, one at a time
    Given tracked issues, open issues nobody pinned, and finished issues
    When a person opens Issues
    Then they see the open tracked issues, and the counts of Not pinned and Done
    When they choose Not pinned
    Then they see the open issues nobody pinned, each with Pin to…, and the address names that list
    And an issue's other actions show when its row is pointed at or focused

  @issues.next-action
  Scenario: An issue's header offers the one next step
    Given an open issue
    When a person opens it
    Then the header says where the issue stands
    And it offers exactly one next step for that state: pin it, pair a companion, start or resume a session, open the session, review the plan, answer in the room, or review the pull request
    And a finished issue offers none

  @issues.parts
  Scenario: An issue's parts show one at a time
    Given an issue with a plan and a session
    When a person opens it
    Then they see its overview, and can choose its description, its plan, its room and its sessions
    And its pull request, when it has one, is a link in the header that opens the pull request's own page
    And what they typed in one part is still there when they come back to it

  @issues.read-description
  Scenario: An issue's description reads in Rubato
    Given a tracked issue whose description on GitHub is Markdown
    When a person opens the issue's description
    Then it is read from GitHub then, and shows rendered, with the issue's labels, author and state
    And HTML in it shows as text
    And its comments are a link to GitHub

  @issues.close-as-yourself
  Scenario: A person closes an issue from Rubato, as themselves
    Given an open tracked issue the person may close on GitHub
    When they choose Close issue in the issue's menu
    Then the issue is closed on GitHub as done, by that person
    And Rubato says so at once, and the issue leaves the Open list when GitHub is next read

  @issues.reopen
  Scenario: A closed issue is reopened from Rubato
    Given an issue closed on GitHub
    When a person chooses Reopen issue in the issue's menu
    Then the issue is open on GitHub again, and back among the open issues

  @issues.remove-is-close-not-planned
  Scenario: Removing an issue closes it as not planned and unpins it
    Given an open issue pinned to the map
    When a person chooses Remove… in the issue's menu
    Then Rubato asks first, and says what removing means
    When they confirm
    Then the issue is closed on GitHub as not planned, and nothing is deleted there
    And its pins are gone from every workspace of the tenant, and it is in neither Open nor Not pinned
    And another person's queue entry for it is still theirs

  @issues.close-from-not-pinned
  Scenario: An issue nobody pinned is closed from the Not pinned list
    Given an open issue nobody pinned
    When a person chooses Close on its row, as done or as not planned
    Then the issue is closed on GitHub and leaves the list

  @issues.change-refused-says-why
  Scenario: A change that is refused says why
    Given a person who may not change an issue, or a GitHub that refuses
    When they try to close it
    Then nothing changes in Rubato, and the reason is said where they acted

  @issues.edit
  Scenario: A person edits an issue's title, description and labels
    Given an open issue the person may edit on GitHub
    When they choose Edit… on its description, change it and save
    Then only what they changed is sent, as themselves, and the description shows what GitHub answered
    And when someone else changed the issue meanwhile, the save is refused, their text stays in the form, and they look again before saving over it
    And what they may not change is off, with the reason

  @issues.comment-once
  Scenario: A person comments on an issue from Rubato, once per press
    Given an issue the person may comment on
    When they write a comment under its description and post it
    Then it is posted on GitHub as them, and Rubato links to it
    And a retry or a second click of that press posts nothing more
    And when GitHub does not answer, Rubato says the comment may be there and does not send it again

  @issues.named-by-title
  Scenario: An issue is named by its title wherever it is listed
    Given a tracked issue
    When a person sees it in the issue list, on the plans board, on Status or on a companion's lane
    Then its title is what they read first and what opens it
    And its key and its state are quiet under it
