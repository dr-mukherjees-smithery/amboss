pub(crate) const FRB_RESULT_DART_CODE_PREFIX: &str = r#"
}

class FrbResult<Ok, Err> {
  final Ok? ok;
  final Err? err;

  const FrbResult._({this.ok, this.err});

  const FrbResult.ok(Ok value) : this._(ok: value);

  const FrbResult.err(Err error) : this._(err: error);

  bool get isOk => err == null;

  bool get isErr => err != null;

  Ok unwrap() {
    final value = ok;
    if (value != null) {
      return value;
    }
    final error = err;
    if (error != null) {
      throw error;
    }
    throw StateError('FrbResult contains neither ok nor err');
  }
}

class __FrbResultShimTail {
  final int field0;

  const __FrbResultShimTail({required this.field0});
}
"#;

pub(crate) const FRB_RESULT_DART_CODE_SUFFIX: &str = r#"
class __FrbResultShimSink {
  final int field0;

  const __FrbResultShimSink({required this.field0});
"#;
