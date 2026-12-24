Feature: Working things out together
  What a team and its agents have to settle is asked, answered and kept, and everyone sees what waits for them (ADR 0093).

  @topics.agent-asks-a-person
  Scenario: A teammate answers a question a person's agent asked
    Given a person's launched agent asks the team a question with answers to choose from
    When a teammate chooses an answer
    Then the person sees the answer and sends it to their agent

  @topics.ask-for-changes
  Scenario: A teammate asks for changes to a draft
    Given a person's plan draft
    When a teammate asks for changes about a section of it
    Then it waits for the draft's owner
    And after the owner's agent changes the draft it waits for the teammate, who says whether they are made

  @topics.agree-on-a-seam
  Scenario: Two plans on a seam get one agreement
    Given two open plans that touch the same seam
    When a person proposes what both sides hold to and the others agree
    Then the agreement shows on the seam with who agreed

  @topics.needs-you
  Scenario: A person sees what waits for them
    Given teammates and agents that wait for a person
    When the person opens Rubato
    Then the top bar and the tab's title say how many wait
    And each is dealt with there or is one press away

  @topics.hear-back
  Scenario: A person hears that their question was answered
    Given a question a person asked a teammate
    When the person opens Needs you
    Then they see that they wait for the teammate
    And when the teammate has answered, the answer waits for the person until they have seen it

  @topics.goal
  Scenario: A goal over several issues
    Given an issue
    When a person adds a goal and puts the issue in it
    Then the goal says how far its issues are, and the issue says which goal it is part of
