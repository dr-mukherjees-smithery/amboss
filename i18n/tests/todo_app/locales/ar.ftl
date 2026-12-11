tasks-count = { $count ->
    [zero] لا مهام ({ $count })
    [one] مهمة واحدة ({ $count })
    [two] مهمتان ({ $count })
    [few] { $count } مهام
    [many] { $count } مهمةً
   *[other] { $count } مهمة
}
