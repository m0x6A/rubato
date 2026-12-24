Feature: The system map
  One shared map above the repositories: parts, the seams between them, and the flows each seam
  carries, read from the versioned map file.

  @map.every-part
  Scenario: The map shows every part of the map file
    Given a map file with parts and seams
    When a person opens Rubato
    Then every part of the map is on the canvas
    And the map's name and version are shown

  @map.by-repo
  Scenario: By repo groups the parts by the repository behind them
    When a person turns on By repo in the map's View menu
    Then each repository's parts are drawn inside one box
    And external parts stay outside every box

  @map.by-repo-readable
  Scenario: By repo can be read: no label covers another label or a part
    When a person turns on By repo, in the structure, data flow or control flow lens
    Then no seam chip, flow label or bundle badge overlaps another or a part card
    And every part's name is whole

  @map.by-repo-bundles
  Scenario: The seams inside one repository fold into a bundle per pair of parts
    Given By repo is on
    Then the seams between two parts of one repository are one line with a badge that keeps any warning
    And the seams that leave a repository are drawn in full
    When the person points at a badge, or selects one of its parts
    Then the bundle opens into its seams, which can be selected and dropped on

  @map.by-repo-arrange
  Scenario: Parts move inside their repository's box, and a box moves with its parts, for everyone
    Given two people with By repo on
    When one of them drags a part inside its box, or a box by its name
    Then the other sees it in its new place, the box fitted to its parts
    And it is still there after a reload
    And a part dragged past the box's edge stays inside it

  @map.by-repo-stays-in-box
  Scenario: A part or a box dropped on another repository's box goes back
    Given a map with two repositories and By repo on
    When a person drops a part, or a whole box, on the other repository's box
    Then it goes back to where it was: moving code between repositories is a map draft

  @map.by-repo-flat-kept
  Scenario: Arranging By repo never moves the flat map
    Given parts and boxes moved with By repo on
    When the person turns By repo off
    Then every part is where the flat map had it

  @map.by-repo-auto-arrange
  Scenario: Auto-arrange in By repo clears only the By repo arrangement, with Undo
    Given By repo is on and the team has moved a box
    When a person presses Auto-arrange
    Then the By repo arrangement is laid out automatically for everyone and the flat map stays
    And Undo brings it back

  @map.flow-label-in-full
  Scenario: A flow label can be read in full on the map
    Given a flow label too long for the space between two parts
    When a person points at it or focuses it
    Then its whole text shows

  @map.shared-layout
  Scenario: A part moved by one person is in the same place for everyone
    Given two people with the map open
    When one of them drags a part to a new place
    Then the other sees the part in its new place
    And it is still there after a reload

  @map.flow-lens
  Scenario: The data flow lens shows the flows each seam carries
    When a person picks the data flow or control flow lens
    Then each declared flow of that kind is an arrow with a head, in its direction
    And a seam without such a flow is a faint plain arrow

  @map.inspect-part-and-seam
  Scenario: Selecting a part or a seam explains it
    When a person selects a part
    Then the inspector says what the part is and which flows reach it
    And what is not next to it steps back
    When they follow one of its seams
    Then the inspector says what the seam carries and who is woken when it breaks

  @map.escape-closes
  Scenario: Escape closes what the panel opened, innermost first
    Given a person who selected a part and opened an issue
    When they press Escape
    Then the issue closes and the part stays selected
    When they press Escape again
    Then the part is no longer selected
    And Escape inside a text field or an open menu does nothing more

  @map.labels-apart
  Scenario: Two seams between the same parts keep their chips apart
    Given two seams that join the same two parts
    When a person reads the flat map
    Then both chips can be read, neither on top of the other

  @map.one-warning-mark
  Scenario: A part or a seam shows one mark for what needs a person, and the inspector says what it is
    Given a seam that two open plans touch
    When a person reads the map
    Then the seam's chip has one ⚠ with a count, and no other count
    And a part says its kind, how many sessions work on it, and one ⚠ with a count when something there needs a person
    When they select the seam
    Then the inspector says first, in words, what the ⚠ counts

  @map.edit-hint
  Scenario: Edit mode says how to edit the map
    When a person turns on Edit map
    Then the map draft's view opens, with its address
    And it says how to add a part, how to draw a seam, and that nothing changes until the draft is merged

  @map.play-journey
  Scenario: A journey plays step by step over the map
    Given the map declares the journey "start a session on an issue"
    When a person plays it
    Then each step lights the arrow and the two parts it crosses
    And they can step forward and back
    And nothing covers the step on the canvas
    And only that step's arrow says what it carries
    And the whole map stays inside the canvas when the player opens above it

  @map.traffic-first
  Scenario: A fresh traffic report is the first thing the map shows
    Given a fresh traffic report for the workspace
    When a person opens the map
    Then it shows the Traffic lens, headed by one line: the calls a minute, the error share, when it was observed and how much the map does not explain
    And the map-versus-territory view carries every number of the report
    And each seam that carried calls is a pipe, heavier for more calls and coloured by its error share
    And each part says its calls a minute in and out
    When the report is not fresh
    Then the map opens on Structure

  @map.traffic-three-states
  Scenario: A part with no calls says what is known about it, and a part nothing can observe is not read as silent
    Given a fresh traffic report with a lookback
    When a person opens the map
    Then a part with no calls in the window but calls in the last day says it was last seen within a day, at full opacity
    And a part the lookback did not see says it was not seen in 7 d, and steps back
    And a part with no service on the map is hatched and says it is not instrumented
    When no lookback has answered yet
    Then a part with no calls says nothing about when it was last seen, and does not step back

  @map.web-on-traffic
  Scenario: The calls the web makes show on the Traffic lens
    Given a server that exports traces
    When the web calls the server
    Then the web sends each call's span to its own server, with the call's trace
    And the server's handling of the call is a child of the web's span, in the same trace

  @map.ghosts-and-discrepancies
  Scenario: Observed traffic the map does not declare shows as ghosts and discrepancies
    Given a traffic report with calls to services the map does not have
    When a person picks the Traffic lens
    Then the unknown services show as ghosts in their own band
    And the declared parts stay where they were
    And a line above the map says in how many things the two differ, and leads to the map-versus-territory view, which lists each

  @map.empty-report-says-so
  Scenario: A traffic report with nothing in it is not read as the map matching
    Given a traffic source that answers with no calls between services
    When a person picks the Traffic lens
    Then the map-versus-territory view says nothing was observed
    And it does not say the observed system matches the map

  @map.dismiss-discrepancy
  Scenario: A person dismisses a discrepancy for the workspace
    Given a discrepancy between the map and the observed traffic
    When a person dismisses it
    Then it leaves the list for everyone in the workspace
    And the map file is not changed

  @map.flow-labels-on-demand
  Scenario: A flow says what it carries where someone is looking
    Given the Data flow or the Control flow lens
    When nothing is selected
    Then every flow is drawn with its dots or rings, and none with its words
    When a person selects or points at a part or a seam
    Then the flows of its seams say what they carry
    And a plan's flows and a scenario's step are always said

  @map.people-of-a-part
  Scenario: A part says who to ask
    Given a map whose part names its people
    When a person selects the part
    Then the inspector says who to ask about it
