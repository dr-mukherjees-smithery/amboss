cancel = Cancel
delete-task-question = Delete task { NUMBER($number) }?
title-and-day = { $title } · day { NUMBER($day) }
tasks-count = { $count ->
    [one] { $count } task
   *[other] { $count } tasks
}
