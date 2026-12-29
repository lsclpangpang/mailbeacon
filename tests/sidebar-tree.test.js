const test = require('node:test');
const assert = require('node:assert/strict');
const treeMod = require('../ui/sidebar-tree.js');

test('decodeMutf7 decodes RFC 3501 §5.1.3 Chinese paths, literal &-, and unpaired & safely', () => {
  assert.equal(treeMod.decodeMutf7('&UXZO1mWHTvZZOQ-'), '其他文件夹');
  assert.equal(treeMod.decodeMutf7('&W1hoYw-'), '存档');
  assert.equal(treeMod.decodeMutf7('R&-D'), 'R&D');
  assert.equal(treeMod.decodeMutf7('Plain/ASCII'), 'Plain/ASCII');
  assert.equal(treeMod.decodeMutf7('Broken&NoDash'), 'Broken&NoDash');
  assert.equal(treeMod.decodeMutf7(''), '');
  assert.equal(treeMod.decodeMutf7(null), '');

  const mutf7Path = '&W1hoYw-/&UXZO1mV2-A/&m47g1g-';
  const decoded = treeMod.decodeMutf7(mutf7Path);
  const parts = decoded.split('/');
  assert.equal(parts.length, 3);
  assert.equal(parts[0], '存档');
  assert.ok(parts[1].endsWith('A'));
  assert.ok(parts[2].length > 0);
});

test('build infers /, ., and \\ delimiters, explicit delimiter, and never falsely splits flat dotted names', () => {
  // 1. Flat folder containing dots stays flat (hasNesting === false)
  const flatDot = treeMod.build([
    { path: 'v1.2 发布', name: 'v1.2 发布', role: 'other' },
    { path: '&UXZO1mWHTvZZOQ-', name: '项目资料', role: 'other' },
  ]);
  assert.equal(flatDot.hasNesting, false);
  assert.equal(flatDot.roots.length, 2);
  assert.equal(flatDot.roots[0].label, 'v1.2 发布');
  assert.equal(flatDot.roots[0].depth, 0);
  assert.equal(flatDot.roots[0].children.length, 0);
  assert.equal(flatDot.roots[1].label, '项目资料', 'preserves single-segment folder display name');

  // 2. Nested folder containing dots splits ONLY on /
  const slashWithDot = treeMod.build([
    { path: '工作/v1.2', name: 'v1.2', role: 'other' },
    { path: 'v1.2 发布', name: 'v1.2 发布', role: 'other' },
  ]);
  assert.equal(slashWithDot.hasNesting, true);
  assert.equal(slashWithDot.roots.length, 2);
  assert.equal(slashWithDot.roots[0].virtual, true);
  assert.equal(slashWithDot.roots[0].label, '工作');
  assert.equal(slashWithDot.roots[0].children.length, 1);
  assert.equal(slashWithDot.roots[0].children[0].label, 'v1.2');
  assert.equal(slashWithDot.roots[0].children[0].depth, 1);
  assert.equal(slashWithDot.roots[1].label, 'v1.2 发布');
  assert.equal(slashWithDot.roots[1].children.length, 0);

  // 3. Dot delimiter with INBOX namespace stripping (Dovecot/Courier)
  const dovecot = treeMod.build([
    { path: 'INBOX.Work.Sub', name: 'Sub', role: 'other' },
    { path: 'INBOX.Work.Sub.Deep', name: 'Deep', role: 'other' },
  ]);
  assert.equal(dovecot.hasNesting, true);
  assert.equal(dovecot.roots.length, 1);
  assert.equal(dovecot.roots[0].label, 'Work');
  assert.equal(dovecot.roots[0].virtual, true);
  assert.equal(dovecot.roots[0].depth, 0);
  assert.equal(dovecot.roots[0].children[0].label, 'Sub');
  assert.equal(dovecot.roots[0].children[0].virtual, false);
  assert.equal(dovecot.roots[0].children[0].path, 'INBOX.Work.Sub');
  assert.equal(dovecot.roots[0].children[0].depth, 1);
  assert.equal(dovecot.roots[0].children[0].children[0].label, 'Deep');
  assert.equal(dovecot.roots[0].children[0].children[0].depth, 2);
  assert.deepEqual(dovecot.ancestorMap.get('INBOX.Work.Sub'), ['group:Work']);
  assert.deepEqual(dovecot.ancestorMap.get('INBOX.Work.Sub.Deep'), ['group:Work', 'INBOX.Work.Sub']);

  // 4. Backslash delimiter inference
  const backslash = treeMod.build([
    { path: 'Projects\\2026\\Q4', name: 'Q4', role: 'other' },
  ]);
  assert.equal(backslash.hasNesting, true);
  assert.equal(backslash.roots[0].label, 'Projects');
  assert.equal(backslash.roots[0].children[0].label, '2026');
  assert.equal(backslash.roots[0].children[0].children[0].label, 'Q4');
  assert.equal(backslash.roots[0].children[0].children[0].depth, 2);

  // 5. Explicit delimiter forward-compatibility
  const explicit = treeMod.build([
    { path: 'Dept:Eng:Core', name: 'Core', role: 'other', delimiter: ':' },
  ]);
  assert.equal(explicit.hasNesting, true);
  assert.equal(explicit.roots[0].label, 'Dept');
  assert.equal(explicit.roots[0].children[0].label, 'Eng');
  assert.equal(explicit.roots[0].children[0].children[0].label, 'Core');
});

test('INBOX and top-level folders with the same name keep their own children in either listing order', () => {
  for (const d of ['/', '.', '\\', ':']) {
    const inbox = 'INBOX' + d + 'Work';
    const paths = ['Work', inbox, inbox + d + 'A', 'Work' + d + 'B'];
    const folders = paths.map(path => ({ path, name: path.split(d).at(-1), role: 'other' }));
    for (const list of [folders, folders.slice().reverse()]) {
      const tree = treeMod.build(list);
      assert.equal(tree.roots.length, 2);
      for (const [parent, child] of [['Work', paths[3]], [inbox, paths[2]]]) {
        const root = tree.roots.find(node => node.path === parent);
        assert.deepEqual(root.children.map(node => node.path), [child]);
        assert.deepEqual(tree.ancestorMap.get(child), [parent]);
        assert.equal(root.label, parent);
        assert.equal(root.children[0].fullDisplayPath, parent + '/' + child.split(d).at(-1));
      }
    }
  }
});

test('same-named virtual parents in separate namespaces have independent, stable collapse keys', () => {
  const paths = ['INBOX/Work/Team/A', 'Work/Team/B'];
  const folders = paths.map(path => ({ path, name: path, role: 'other' }));
  for (const list of [folders, folders.slice().reverse()]) {
    const tree = treeMod.build(list);
    assert.equal(tree.roots.length, 2);
    assert.deepEqual(tree.ancestorMap.get(paths[0]), ['group:INBOX/Work', 'group:INBOX/Work/Team']);
    assert.deepEqual(tree.ancestorMap.get(paths[1]), ['group:Work', 'group:Work/Team']);
  }
  const mixed = treeMod.build([folders[0], { path: 'Work', name: 'Work', role: 'other' }]);
  assert.equal(mixed.roots.length, 2);
  assert.equal(mixed.roots[0].virtual, true);
  assert.equal(mixed.roots[1].children.length, 0);
});

test('build keeps [Gmail]/Important at root, synthesizes & upgrades virtual parents, and populates ancestorMap', () => {
  const mutf7Nested = '&W1hoYw-/&UXZO1mV2-A/&m47g1g-';
  const mutf7Leaf = treeMod.decodeMutf7('&m47g1g-');
  const tree = treeMod.build([
    { path: '[Gmail]/Important', name: '重要邮件', role: 'important' },
    { path: '工作/项目A/预算', name: '预算', role: 'other' },
    { path: '工作', name: '工作', role: 'other' }, // appears AFTER child — must upgrade virtual parent in place
    { path: '归档资料/2026', name: '2026', role: 'other' },
    { path: mutf7Nested, name: mutf7Leaf, role: 'other' },
  ]);

  assert.equal(tree.hasNesting, true);
  // [Gmail]/Important stays root at depth 0 with zero children
  const important = tree.roots[0];
  assert.equal(important.path, '[Gmail]/Important');
  assert.equal(important.label, '重要邮件');
  assert.equal(important.depth, 0);
  assert.equal(important.children.length, 0);
  assert.deepEqual(tree.ancestorMap.get('[Gmail]/Important'), []);

  // Upgraded selectable parent preserves first-child order & real path nodeKey
  const work = tree.roots[1];
  assert.equal(work.virtual, false);
  assert.equal(work.path, '工作');
  assert.equal(work.nodeKey, '工作');
  assert.equal(work.depth, 0);
  assert.equal(work.children[0].virtual, true);
  assert.equal(work.children[0].nodeKey, 'group:工作/项目A');
  assert.equal(work.children[0].children[0].path, '工作/项目A/预算');
  assert.equal(work.children[0].children[0].depth, 2);
  assert.deepEqual(tree.ancestorMap.get('工作'), []);
  assert.deepEqual(tree.ancestorMap.get('工作/项目A/预算'), ['工作', 'group:工作/项目A']);

  // Pure virtual \Noselect parent
  const archive = tree.roots[2];
  assert.equal(archive.virtual, true);
  assert.equal(archive.path, null);
  assert.equal(archive.nodeKey, 'group:归档资料');
  assert.equal(archive.children[0].path, '归档资料/2026');
  assert.deepEqual(tree.ancestorMap.get('归档资料/2026'), ['group:归档资料']);

  // MUTF-7 3-level nested path
  const mutf7Root = tree.roots[3];
  assert.equal(mutf7Root.virtual, true);
  assert.equal(mutf7Root.label, '存档');
  assert.equal(mutf7Root.children[0].children[0].path, mutf7Nested);
  assert.equal(mutf7Root.children[0].children[0].depth, 2);
  assert.equal(tree.ancestorMap.get(mutf7Nested).length, 2);
});


test('decodeMutf7 handles UTF-16 surrogate pairs and odd/partial base64 chunks cleanly, and INBOX/Work offline entry uses leaf label', () => {
  // Surrogate pair: U+1F4C1 (📁) encodes in MUTF-7 as &2D3cwQ-
  assert.equal(treeMod.decodeMutf7('&2D3cwQ-'), '📁');
  assert.equal(treeMod.decodeMutf7('&2D3cwQ-/Sub'), '📁/Sub');
  // Odd / partial base64 chunk (< 16 bits): yields empty string without throwing or emitting garbage
  assert.equal(treeMod.decodeMutf7('&A-'), '');
  assert.equal(treeMod.decodeMutf7('Prefix&A-Suffix'), 'PrefixSuffix');

  // Offline saved_folders fallback: INBOX/Work with name === path strips INBOX and uses leaf "Work"
  const offlineInbox = treeMod.build([
    { path: 'INBOX/Work', name: 'INBOX/Work', role: 'other' },
    { path: '&2D3cwQ-/Sub', name: 'Sub', role: 'other' },
  ]);
  assert.equal(offlineInbox.hasNesting, true);
  assert.equal(offlineInbox.roots[0].label, 'Work');
  assert.equal(offlineInbox.roots[0].fullDisplayPath, 'Work');
  assert.equal(offlineInbox.roots[0].depth, 0);
  assert.equal(offlineInbox.roots[1].label, '📁');
  assert.equal(offlineInbox.roots[1].children[0].label, 'Sub');
});
