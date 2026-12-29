(function (root) {
  "use strict";

  /**
   * RFC 3501 §5.1.3 Modified UTF-7 decoder (mirrors src-tauri/src/imap.rs decode_mutf7).
   */
  function decodeMutf7(input) {
    const s = String(input ?? "");
    let out = "";
    let i = 0;
    while (i < s.length) {
      const amp = s.indexOf("&", i);
      if (amp === -1) {
        out += s.slice(i);
        break;
      }
      out += s.slice(i, amp);
      const dash = s.indexOf("-", amp + 1);
      if (dash === -1) {
        out += "&" + s.slice(amp + 1);
        break;
      }
      const chunk = s.slice(amp + 1, dash);
      i = dash + 1;
      if (chunk.length === 0) {
        out += "&";
        continue;
      }
      let bits = 0;
      let nbits = 0;
      const units = [];
      for (let k = 0; k < chunk.length; k++) {
        const code = chunk.charCodeAt(k);
        let v = -1;
        if (code >= 65 && code <= 90) v = code - 65;
        else if (code >= 97 && code <= 122) v = code - 97 + 26;
        else if (code >= 48 && code <= 57) v = code - 48 + 52;
        else if (code === 43) v = 62;
        else if (code === 44) v = 63;
        else continue;
        bits = (bits << 6) | v;
        nbits += 6;
        if (nbits >= 16) {
          nbits -= 16;
          units.push((bits >>> nbits) & 0xffff);
          bits &= (1 << nbits) - 1;
        }
      }
      if (units.length) {
        for (let u = 0; u < units.length; u += 4096) {
          out += String.fromCharCode.apply(null, units.slice(u, u + 4096));
        }
      }
    }
    return out;
  }

  function isValidDelimiterChar(ch) {
    return typeof ch === "string" && ch.length === 1 && /[^a-zA-Z0-9_\s\u4e00-\u9fff]/.test(ch);
  }

  function inferFolderDelimiter(f, decoded) {
    if (typeof f.delimiter === "string" && f.delimiter.length > 0) {
      return f.delimiter;
    }
    const name = typeof f.name === "string" ? f.name : "";
    if (name && decoded !== name && decoded.endsWith(name)) {
      const prefix = decoded.slice(0, decoded.length - name.length);
      const candidate = prefix.slice(-1);
      if (isValidDelimiterChar(candidate)) return candidate;
    }
    return null;
  }

  function splitFolderSegments(f, decoded, fallbackDelimiter) {
    const ownDelim = inferFolderDelimiter(f, decoded);
    let delim = ownDelim;
    if (!delim) {
      if (fallbackDelimiter && decoded.includes(fallbackDelimiter)) {
        if (fallbackDelimiter === "." && f.name && f.name === decoded && /\s/.test(decoded)) {
          delim = null;
        } else {
          delim = fallbackDelimiter;
        }
      } else if (!fallbackDelimiter && decoded.includes("/")) {
        delim = "/";
      }
    }
    let segments = delim ? decoded.split(delim).filter(Boolean) : [decoded || f.name || f.path];
    if (!segments.length) segments = [f.name || decoded || f.path];
    const namespace = segments.length > 1 && segments[0].toUpperCase() === "INBOX"
      ? segments.shift() + delim
      : "";
    return { delim, segments, namespace };
  }

  /**
   * Build a hierarchical folder tree from flat IMAP Folder objects `{ path, name, role, delimiter? }`.
   * Returns `{ hasNesting: boolean, roots: TreeNode[], ancestorMap: Map<string, string[]> }`.
   */
  function build(folders) {
    const list = Array.isArray(folders) ? folders : [];
    const roots = [];
    const ancestorMap = new Map();

    let fallbackDelimiter = null;
    const decodedList = list.map((f) => (f && f.path != null ? decodeMutf7(f.path) : ""));
    for (let i = 0; i < list.length; i++) {
      const f = list[i];
      if (!f || !f.path || f.role === "important") continue;
      const d = inferFolderDelimiter(f, decodedList[i]);
      if (d) {
        fallbackDelimiter = d;
        break;
      }
    }

    // Hide INBOX only when the displayed root is unambiguous. Keep the
    // existing group:<displayPath> collapse keys for those folders.
    const rootNamespaces = new Map();
    const paths = list.map((f, i) => {
      if (!f?.path || f.role === "important") return null;
      const parts = splitFolderSegments(f, decodedList[i], fallbackDelimiter);
      const root = parts.segments[0];
      if (!rootNamespaces.has(root)) rootNamespaces.set(root, new Set());
      rootNamespaces.get(root).add(parts.namespace);
      return parts;
    });
    const nodeBySegmentKey = new Map();

    for (let i = 0; i < list.length; i++) {
      const f = list[i];
      if (!f || !f.path) continue;
      const decoded = decodedList[i];

      // Special role === "important" (e.g. [Gmail]/Important) ALWAYS stays a root node.
      if (f.role === "important") {
        const label = f.name || decoded || f.path;
        roots.push({
          virtual: false,
          path: f.path,
          nodeKey: f.path,
          label,
          fullDisplayPath: label,
          role: f.role,
          depth: 0,
          children: [],
          folder: f,
        });
        continue;
      }

      const { delim, segments, namespace } = paths[i];
      const displayPrefix = rootNamespaces.get(segments[0]).size > 1 ? namespace : "";
      const leafLabel = f.name && (!delim || !f.name.includes(delim))
        ? f.name
        : segments[segments.length - 1];

      let parentChildren = roots;
      const prefixSegments = [];

      for (let idx = 0; idx < segments.length; idx++) {
        const seg = segments[idx];
        prefixSegments.push(seg);
        // Match real folders and virtual parents by path, never by display name.
        const segKey = [namespace, ...prefixSegments].join("\u0000");
        const isLeaf = idx === segments.length - 1;

        if (!isLeaf) {
          let container = nodeBySegmentKey.get(segKey);
          if (!container) {
            const displayPath = displayPrefix + prefixSegments.join("/");
            container = {
              virtual: true,
              path: null,
              nodeKey: "group:" + displayPath,
              label: idx === 0 ? displayPath : seg,
              fullDisplayPath: displayPath,
              role: "other",
              depth: idx,
              children: [],
              folder: null,
            };
            nodeBySegmentKey.set(segKey, container);
            parentChildren.push(container);
          }
          parentChildren = container.children;
        } else {
          const label = idx === 0 ? displayPrefix + leafLabel : leafLabel;
          const displayPath = idx === 0
            ? label
            : displayPrefix + [...prefixSegments.slice(0, -1), label].join("/");
          const existing = nodeBySegmentKey.get(segKey);
          if (existing && existing.virtual) {
            // Upgrade virtual parent in place to a real selectable parent folder.
            existing.virtual = false;
            existing.path = f.path;
            existing.nodeKey = f.path;
            existing.label = label;
            existing.fullDisplayPath = displayPath;
            existing.role = f.role || "other";
            existing.folder = f;
          } else {
            const node = {
              virtual: false,
              path: f.path,
              nodeKey: f.path,
              label,
              fullDisplayPath: displayPath,
              role: f.role || "other",
              depth: idx,
              children: [],
              folder: f,
            };
            if (!existing) nodeBySegmentKey.set(segKey, node);
            parentChildren.push(node);
          }
        }
      }
    }

    let hasNesting = false;
    function walk(nodes, depth, ancestors) {
      for (const node of nodes) {
        node.depth = depth;
        if (depth > 0 || node.children.length > 0) hasNesting = true;
        if (!node.virtual && node.path) {
          ancestorMap.set(node.path, ancestors.slice());
        }
        if (node.children.length > 0) {
          walk(node.children, depth + 1, [...ancestors, node.nodeKey]);
        }
      }
    }
    walk(roots, 0, []);

    return { hasNesting, roots, ancestorMap };
  }

  const api = { decodeMutf7, build };
  if (typeof module === "object" && module && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.MailBeaconSidebarTree = api;
  }
})(typeof window !== "undefined" ? window : globalThis);
