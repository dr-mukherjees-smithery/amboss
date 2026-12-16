// The Dart side of `tests/dart_layer.rs`, compiled beside the fixture's
// Dart typed layer, flatc's readers and the catalog's `phrase_text.dart`
// against `flat_buffers`: it reads what the core wrote into the folder it
// is handed, checks it against what the core held, and writes what it sends
// there for the core to read – a set and a map in the order Dart's `Set`
// and `Map` hand them.

import 'dart:io';

import 'package:fixture_dart/fixture.dart';
import 'package:fixture_dart/phrase_text.dart';

late Directory folder;

List<int> read(String name) => File('${folder.path}/$name').readAsBytesSync();

void write(String name, List<int> bytes) =>
    File('${folder.path}/$name').writeAsBytesSync(bytes);

void expect(bool holds, String what) {
  if (!holds) throw StateError('not as the core held it: $what');
}

/// What a phrase's wording is called with: the text's key and its values,
/// as the app's `AppLocalizations` is called.
final class Wording {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      '${invocation.memberName}${invocation.positionalArguments}';
}

void readsWhatTheCoreWrote() {
  final shelf = ShelfView(read('shelf.bin'));
  expect(shelf.labels.length == 2, 'shelf.bin: the labels');
  expect(
    shelf.labels.entries.any((e) => e.key.row == 2 && e.key.column == 1 && e.value == 'poems'),
    'shelf.bin: the label of 2/1',
  );
  expect(shelf.ids.length == 2 && shelf.ids.contains(BookId(3)) && shelf.ids.contains(BookId(7)),
      'shelf.bin: the ids');
  expect(shelf.spots.length == 1 && shelf.spots.first.row == 1 && shelf.spots.first.column == 9,
      'shelf.bin: the spots');
  expect(shelf.kinds.length == 2 && shelf.kinds[Kind.poem] == 1 && shelf.kinds[Kind.essay] == 0,
      'shelf.bin: the kinds');
  final notices = NoticesView(read('notices.bin'));
  final told = notices.told;
  expect(told.length == 2, 'notices.bin: what was told');
  final shelved = told[0];
  expect(shelved is CorePhrase_Shelved && shelved.title == 'Emma' && shelved.count == 3,
      'notices.bin: the first notice its phrase');
  expect(told[1] is CorePhrase_ShelfEmptied, 'notices.bin: the second notice its phrase');
  expect(shelved.text(Wording()) == 'Symbol("shelved")[Emma, 3]',
      'notices.bin: the phrase worded by its key and values');
  print('read: the shelf, the notices as their phrases, worded');
}

void sendsItsCalls() {
  write('clear.bin', ShelfModelEvent.clear());
  write(
    'unordered.bin',
    ShelfModelEvent.label(
      labels: {
        const SpotT(row: 9, column: 1): 'c',
        const SpotT(row: 1, column: 2): 'a',
        const SpotT(row: 5, column: 5): 'b',
      },
      ids: {BookId(500), BookId(3), BookId(70000), BookId(7)},
      covers: {},
    ),
  );
  write(
    'long_title.bin',
    ShelfModelEvent.retitle(title: TitleT(text: 'A' * 61), kinds: {}),
  );
  print('sent: clear, a label of a set and a map unsorted, a title too long');
}

/// The phrase of the long title's refusal, as an emitted event's refusal
/// crosses: a `PhraseMessage`, the most characters its value.
void readsTheRefusal() {
  final phrase = PhraseMessage(read('title_refused.bin')).phrase;
  expect(phrase is CorePhrase_TitleTooLong && phrase.most == 60,
      'title_refused.bin: the refusal its phrase, with its value');
  expect(phrase.text(Wording()) == 'Symbol("titleTooLong")[60]',
      'title_refused.bin: the phrase worded by its key and value');
  print('read: the refused title as its phrase, worded');
}

void main(List<String> arguments) {
  folder = Directory(arguments[0]);
  if (arguments.length > 1 && arguments[1] == 'refused') {
    readsTheRefusal();
    return;
  }
  readsWhatTheCoreWrote();
  sendsItsCalls();
}
