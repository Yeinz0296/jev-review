# jev-review

jev-review asks Jev questions about a Markdown article and shows how the answers compare with the writer's targets.

## Language

**Score**:
A question that Jev answers on a scale from 1 to 10, such as "Headline".
_Avoid_: rating

**Check**:
A yes/no question that Jev answers as a percent of yes, such as "Long stretch with no heading".
_Avoid_: test, flag

**Metric**:
One **Score** or **Check**, with its mean, minimum and maximum over all runs.
_Avoid_: result, stat

**Item**:
One section, other headline, image or rendered resume page that Jev answers the same set of questions about. Each **Item** gets its own **Metrics**.
_Avoid_: part, unit, subject, entry

**Target**:
The lowest or highest mean that the writer accepts for one **Metric**, or for one question on every **Item** of a kind, such as ">= 7" or "<= 30".
_Avoid_: threshold, goal, limit

**Miss**:
A **Target** that the mean does not meet.
_Avoid_: failure

**Borderline**:
A **Target** that falls between the minimum and maximum of the runs, so one more run can change the **Miss**.
_Avoid_: close call, flaky

**Grade**:
How one article's **Metrics**, and the **Metrics** of its **Items**, compare with their **Targets**. A grade shows each **Target** as met or missed, marks the **Borderline** ones, and says if the article passed.
_Avoid_: verdict, outcome, judgement, target check
