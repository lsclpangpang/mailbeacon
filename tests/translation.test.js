const test = require("node:test");
const assert = require("node:assert/strict");
const { parts, collect } = require("../ui/translation.js");

test("translation preserves whitespace, newlines, numbers, URLs and email addresses", () => {
  const seen = [];
  const text = "  Invoice  \r\n12345\nPay https://example.org/a?x=8 or mail a+b@example.org\t";
  assert.equal(parts(text, value => { seen.push(value); return "[" + value + "]"; }),
    "  [Invoice]  \r\n12345\n[Pay] https://example.org/a?x=8 [or mail] a+b@example.org\t");
  assert.deepEqual(seen, ["Invoice", "Pay", "or mail"]);
});

test("long runs round-trip without splitting supplementary characters", () => {
  const text = "a".repeat(1799) + "🙂" + "Long paragraph. ".repeat(625);
  let count = 0;
  assert.equal(parts(text, value => {
    assert.ok(value.length <= 1800);
    assert.ok(value.isWellFormed());
    count++;
    return value;
  }), text);
  assert.ok(count > 4);
});

function fixture(lines) {
  const container = { closest: () => null, ownerDocument: {
    defaultView: { getComputedStyle: () => ({ display: "block" }) },
    createTreeWalker: () => {
      const it = lines.values();
      return { nextNode() {
        const { value, done } = it.next();
        return done ? null : { data: value, parentElement: container };
      } };
    },
  } };
  return container;
}

test("translation collects unique text in order and enforces the native bounds", () => {
  assert.deepEqual(collect([fixture([" Hello ", "Hello", "123"]), fixture(["Hello\nWorld"])]), ["Hello", "World"]);
  assert.throws(() => collect([fixture(Array.from({length:1025}, (_, i) => "text" + i))]), /邮件过长/);
  assert.throws(() => collect([fixture(["x".repeat(524289)])]), /邮件过长/);
});
