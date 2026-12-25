"""Joins the paragraphs of an EPUB that were broken in the middle of a sentence.

    python tools/epub_repair.py --check book.epub       says whether the book needs it, writes nothing
    python tools/epub_repair.py book.epub [new.epub]    writes the repaired copy; the book stays as it is

Such books come from a conversion that made a paragraph of every printed line. The text, its markup,
pictures and links stay; only what the repair touches is rewritten. A book whose paragraphs are whole is
refused. The copy is marked in its metadata, <meta name="book-reader:repair" content="Fixed"/>, so that an
app can tell it from the broken one. Needs Python 3.10 or later and nothing else.

Exit codes: 0 repaired (or, with --check, needs repair), 1 error, 3 nothing to repair.
"""
import argparse
import collections
import html
import json
import os
import posixpath
import re
import statistics
import sys
import zipfile
from urllib.parse import quote, unquote
from xml.dom import Node, minidom
from xml.parsers.expat import ExpatError

# A book is broken when this share of its paragraphs, and at least this many, go on from the one before.
BROKEN_SHARE = 0.10
BROKEN_COUNT = 20
# Wrapped prose has longer lines than this; shorter ones are verse.
PROSE_LINE = 35
# A file longer than this (in characters) is split between paragraphs, or the reader opens it slowly.
FILE_CHARS = 200_000

INLINE = set('a abbr b bdi bdo big br cite code del dfn em font i ins kbd mark q rp rt ruby s samp small '
             'span strike strong sub sup tt u var wbr'.split())
CONTAINERS = {'body', 'div', 'section', 'article', 'main'}
HEADINGS = {'h1', 'h2', 'h3', 'h4', 'h5', 'h6'}
# Zero specificity, so that every rule of the book wins over these.
STYLE = (':where(p.repaired){margin:0}'
         ':where(h2.repaired){text-align:center;text-indent:0;margin:1.5em 0 1em}')

WORDS = 'Книга|Розділ|Глава|Частина|Часть|Раздел|Chapter|Part|Book'
ALONE = 'Інтерлюдія|Епілог|Пролог|Эпилог|Интерлюдия|Epilogue|Prologue|Interlude'
ORDINAL = r"(?:[\w’'ʼ]+\s+)?[\w’'ʼ]+(?:ий|ій|а|я|ая|ый|ой)"
NUMBER = r'[IVXLІХ]+|\d+|' + ORDINAL + r'|(?:One|Two|Three|Four|Five|Six|Seven|Eight|Nine|Ten)'
CHAPTER = re.compile(rf'^(?:(?:{WORDS})\s+(?:{NUMBER})|{ALONE})\.?$')
FIRST = re.compile(r"^(?:Розділ|Глава|Chapter)\s+(?:перш|перв|1\b|I\b|One\b)")
CAUGHT = re.compile(rf"(?<=[.!?…»”'’\"])\s+((?:Книга [IVXІХ]+\s+)?(?:Розділ|Глава) "
                    rf"(?:(?:двадцять|двадцать|тридцять|тридцать|сорок)\s+)?[\w’'ʼ]+(?:ий|ій|ый|ой|ая|а|я)\.?)"
                    r"\s+(?=[—«“'’\"]?\s*[A-ZА-ЯІЇЄҐ])")
SENTENCE_END = re.compile(r"""[.!?…][»”"'’)\]*]*$|[»”]$""")
CAPS = re.compile(r"^[^\W\d_][^\W\d_’'.\-]+(?:\s+|,\s*)[^\W\d_]")
# The mark of a repaired book, a `meta` in its OPF file.
MARK, MARKED = 'book-reader:repair', 'Fixed'
GLUED = ',.;:!?)»”…'


class NothingToRepair(Exception):
    """The book's paragraphs are whole, or it isn't prose."""


class CannotRepair(Exception):
    """The file isn't a book this tool can change safely."""


# ---- The rules: which lines belong together

def starts_inside(text):
    """Whether a paragraph starts in the middle of a sentence."""
    if text[:1] in GLUED:
        return True
    return bool(re.match(r'(?:[—–-]\s+)?[^\W\d_]', text)) and text.lstrip('—–- \t')[:1].islower()


def is_caps(text):
    """Whether a line starts with words in capitals, such as the author under an epigraph."""
    found = CAPS.match(text)
    return bool(found) and found[0].isupper()


def verse_lines(lines):
    """The numbers of the lines that stand in a run of three or more short capitalised ones."""
    found, run = set(), []
    for i, text in enumerate(lines + ['']):
        if (text and len(text) < 48 and text.lstrip('«“„"—– ')[:1].isupper()
                and not SENTENCE_END.search(text)):
            run.append(i)
        else:
            if len(run) >= 3:
                found.update(run)
            run = []
    return found


def goes_on(before, after, in_verse=False):
    """Whether the paragraph `after` is the rest of `before`."""
    if CHAPTER.match(before) or CHAPTER.match(after) or is_caps(after):
        return False
    if starts_inside(after):
        return True
    if in_verse or is_caps(before) or SENTENCE_END.search(before):
        return False
    # Speech or a quotation after "he said:" starts a paragraph of its own.
    if re.search(r'(?::|[:;,.!?][—–-]|\*)$', before):
        return False
    return not re.match(r'[—–]\s', after) or before.endswith((',', '—'))


def false_headings(titles):
    """The headings a converter put in by counting lines: "Title - 500", "Title - 1000" and so on."""
    numbers = collections.defaultdict(list)
    for title in titles:
        found = re.match(r'(.*\D)(\d+)$', title)
        if found:
            numbers[found[1]].append(int(found[2]))
    false = set()
    for prefix, found in numbers.items():
        steps = {b - a for a, b in zip(found, found[1:])}
        if len(found) >= 5 and len(steps) == 1 and steps.pop() >= 10:
            false.update(f'{prefix}{n}' for n in found)
    return false


# ---- XML

def parse(data):
    """A document of the book. Entities XML doesn't know, such as &nbsp;, become characters."""
    declared = re.match(rb'\s*<\?xml[^>]*encoding=["\']([\w.-]+)', data)
    encoding = 'utf-16' if data[:2] in (b'\xff\xfe', b'\xfe\xff') else declared[1].decode() if declared else 'utf-8'
    text = data.decode('utf-8-sig' if encoding.lower() in ('utf-8', 'utf8') else encoding)
    text = re.sub(r'^\s*<\?xml[^>]*\?>', '', text)

    def known(found):
        name = found[1]
        if name in ('amp', 'lt', 'gt', 'quot', 'apos'):
            return found[0]
        return ''.join(f'&#{ord(c)};' for c in html.entities.html5.get(name + ';', '')) or found[0]
    return minidom.parseString(re.sub(r'&(\w+);', known, text).encode('utf-8'))


def serialize(document):
    return b'<?xml version="1.0" encoding="utf-8"?>\n' + b'\n'.join(
        n.toxml().encode('utf-8') for n in document.childNodes)


def elements(node):
    """The element's child elements."""
    return [n for n in node.childNodes if n.nodeType == Node.ELEMENT_NODE]


def every(node, *names):
    """Every element inside with one of the names, in reading order; all of them with no names."""
    for child in elements(node):
        if not names or child.localName in names:
            yield child
        yield from every(child, *names)


def raw_text(node):
    if node.nodeType in (Node.TEXT_NODE, Node.CDATA_SECTION_NODE):
        return node.data
    return ''.join(raw_text(n) for n in node.childNodes if n.nodeType != Node.COMMENT_NODE)


def text_of(node):
    """The element's text as a reader sees it, with the white space collapsed."""
    return re.sub(r'\s+', ' ', raw_text(node)).strip()


def is_text(node):
    """Whether the element is a paragraph of nothing but text."""
    return (node.localName in ('p', 'div') and all(e.localName in INLINE for e in every(node))
            and bool(text_of(node)))


def make(document, like, tag, text='', /, **attributes):
    """A new element in the namespace, and with the prefix, of the element `like`."""
    full = f'{like.prefix}:{tag}' if like.prefix else tag
    made = document.createElementNS(like.namespaceURI, full)
    for key, value in attributes.items():
        made.setAttribute(key, value)
    if text:
        made.appendChild(document.createTextNode(text))
    return made


def rename(document, node, name, cls=None):
    """The element under another name, in the same place and with the same content."""
    made = make(document, node, name)
    for key, value in node.attributes.items():
        made.setAttribute(key, value)
    if cls:
        made.setAttribute('class', cls)
    while node.firstChild:
        made.appendChild(node.firstChild)
    node.parentNode.replaceChild(made, node)
    return made


def last_text(node):
    """The last text inside the element, or None when it ends with something else."""
    for child in reversed(node.childNodes):
        if child.nodeType == Node.TEXT_NODE:
            if child.data.strip():
                return child
        elif child.nodeType == Node.ELEMENT_NODE:
            if text_of(child):
                return last_text(child)
            if child.localName != 'br' and child.localName != 'a' and child.localName != 'span':
                return None
    return None


def first_text(node):
    """The first text inside the element."""
    for child in node.childNodes:
        if child.nodeType == Node.TEXT_NODE and child.data.strip():
            return child
        if child.nodeType == Node.ELEMENT_NODE and text_of(child):
            return first_text(child)
    return None


# ---- The book

class Page:
    """One XHTML file of the book's reading order."""

    def __init__(self, path, data):
        self.path = path
        self.document = parse(data)
        self.root = self.document.documentElement
        self.body = next(every(self.root, 'body'), None)
        self.changed = False
        if self.body is None:
            raise CannotRepair(f'{path} has no text')

    @property
    def content(self):
        """The element that holds the paragraphs: the body, or the one wrapper inside it."""
        node = self.body
        while True:
            inside = elements(node)
            if len(inside) != 1 or inside[0].localName not in CONTAINERS or is_text(inside[0]):
                return node
            node = inside[0]

    def look(self):
        """What must be the same for two files to become one: styles, wrappers, the text's attributes."""
        head = next(every(self.root, 'head'), None)
        styles = [] if head is None else [
            (e.localName, e.getAttribute('href'), e.getAttribute('media'), raw_text(e))
            for e in every(head, 'link', 'style')]
        chain, node = [], self.content
        while node is not self.root:
            chain.append((node.localName, sorted((k, v) for k, v in node.attributes.items() if k != 'id')))
            node = node.parentNode
        return posixpath.dirname(self.path), styles, chain, self.root.getAttribute('dir')

    def shell(self):
        """The file with its head and wrappers but none of its content."""
        content = self.content
        kept = list(content.childNodes)
        for node in kept:
            content.removeChild(node)
        # A mark, because an empty wrapper can't be told from the content's own element.
        content.setAttribute('data-repair', 'content')
        data = serialize(self.document)
        content.removeAttribute('data-repair')
        for node in kept:
            content.appendChild(node)
        return data


class Book:
    def __init__(self, path):
        try:
            self.zip = zipfile.ZipFile(path)
            container = parse(self.zip.read('META-INF/container.xml'))
            self.opf_path = next(every(container, 'rootfile')).getAttribute('full-path')
            self.opf = parse(self.zip.read(self.opf_path))
            self.manifest = next(every(self.opf, 'manifest'))
            self.spine = next(every(self.opf, 'spine'))
        except (OSError, zipfile.BadZipFile, KeyError, StopIteration, ExpatError) as error:
            raise CannotRepair(f'not an EPUB: {error}') from error
        self.items = {i.getAttribute('id'): i for i in every(self.manifest, 'item')}
        paths = []
        for ref in every(self.spine, 'itemref'):
            item = self.items.get(ref.getAttribute('idref'))
            if item is not None:
                paths.append(self.path_of(item))
        self.refuse_locked(paths)
        try:
            self.pages = [Page(p, self.zip.read(p)) for p in dict.fromkeys(paths)]
            self.navigation = {self.path_of(i): i for i in self.items.values()
                               if i.getAttribute('media-type') == 'application/x-dtbncx+xml'
                               or 'nav' in i.getAttribute('properties').split()}
            in_spine = {p.path: p for p in self.pages}
            self.contents = {p: in_spine[p].document if p in in_spine else parse(self.zip.read(p))
                             for p in self.navigation}
        except (KeyError, ExpatError, UnicodeDecodeError, LookupError) as error:
            raise CannotRepair(f'a file of the book cannot be read: {error}') from error

    @property
    def mark(self):
        """What the book's metadata say of a repair, '' when nothing."""
        return next((m.getAttribute('content') for m in every(self.opf, 'meta')
                     if m.getAttribute('name') == MARK), '')

    def set_mark(self):
        """Notes in the metadata that the book has been repaired."""
        if not self.mark:
            metadata = next(every(self.opf, 'metadata'))
            # A `meta` belongs to the package's namespace whatever prefix the metadata's own element has.
            metadata.appendChild(make(self.opf, metadata, 'meta', name=MARK, content=MARKED))

    def path_of(self, item):
        """Where a manifest item is in the archive."""
        return posixpath.normpath(posixpath.join(posixpath.dirname(self.opf_path),
                                                 unquote(item.getAttribute('href'))))

    def refuse_locked(self, paths):
        """Stops at a book whose text is encrypted. Encrypted fonts are fine, they are copied as they are."""
        if 'META-INF/encryption.xml' in self.zip.namelist():
            locked = {unquote(e.getAttribute('URI'))
                      for e in every(parse(self.zip.read('META-INF/encryption.xml')), 'CipherReference')}
            if locked & set(paths):
                raise CannotRepair('the book is protected (DRM)')


def runs(node):
    """Runs of paragraphs that follow one another with nothing between them and look alike."""
    if node.localName in CONTAINERS:
        run, look = [], None
        for child in elements(node):
            its = (child.localName, child.getAttribute('class'), child.getAttribute('style'))
            if is_text(child):
                if its != look and run:
                    yield run
                    run = []
                run.append(child)
                look = its
            elif run:
                yield run
                run = []
        if run:
            yield run
    for child in elements(node):
        if not is_text(child):
            yield from runs(child)


def survey(pages):
    """How many paragraphs the book has and how many of them go on from another; stops when it is sound."""
    total, cut = 0, []
    for page in pages:
        for run in runs(page.body):
            lines = [text_of(e) for e in run]
            total += len(lines)
            cut += [len(a) for a, b in zip(lines, lines[1:]) if starts_inside(b) and not SENTENCE_END.search(a)]
    result = {'paragraphs': total, 'broken': len(cut)}
    if len(cut) < BROKEN_COUNT or len(cut) < BROKEN_SHARE * total:
        raise NothingToRepair(f'its paragraphs are whole ({len(cut)} of {total} look broken)', result)
    if statistics.median(cut) < PROSE_LINE:
        raise NothingToRepair('its lines are short, this looks like verse', result)
    return result


class Repair:
    """Changes a broken book in memory."""

    def __init__(self, book):
        self.book = book
        self.pages = book.pages
        self.report = survey(self.pages)
        self.words = {w.lower() for p in self.pages for w in re.findall(r'[^\W\d_]+', text_of(p.body))}
        titles = [text_of(h) for p in self.pages for h in every(p.body, *HEADINGS)]
        self.false = false_headings(titles)
        self.has_chapters = sum(t not in self.false for t in titles) >= 3
        self.chapters = []
        self.hyphens = 0
        # Where each address of the old book is now: (file, id or '') -> element.
        self.places = {}
        self.addresses = {}
        # The file each link stood in: its address is counted from there.
        self.bases = {}
        self.gone = set()

    def put(self, path, name, node):
        """Notes which element an address of the old book leads to."""
        self.places[path, name] = node
        self.addresses.setdefault(node, []).append((path, name))

    def move_places(self, old, new):
        """Leads the addresses of one element to another."""
        for path, name in self.addresses.pop(old, []):
            self.put(path, name, new)

    def run(self):
        for page in self.pages:
            for node in every(page.body):
                if node.getAttribute('id'):
                    self.put(page.path, node.getAttribute('id'), node)
                if node.localName in ('a', 'area'):
                    self.bases[node] = page.path
        self.merge_pages(self.drop_false_headings())
        if not self.has_chapters:
            self.find_chapters()
        joined = 0
        for page in self.pages:
            for run in list(runs(page.body)):
                joined += self.join_run(page, run)
        self.split_pages()
        self.fix_contents()
        self.fix_links()
        for page in self.pages:
            if page.changed:
                head = next(every(page.root, 'head'), None)
                if head is not None:
                    # First in the head: the book's own styles come after and win.
                    head.insertBefore(make(page.document, head, 'style', STYLE, type='text/css'), head.firstChild)
        self.book.set_mark()
        self.report.update(joined=joined, chapters=len(self.chapters), false_headings=len(self.false),
                           hyphens=self.hyphens)

    def drop_false_headings(self):
        """Takes the counted headings out; returns the files that started with one."""
        opened = set()
        for page in self.pages:
            for heading in [h for h in every(page.body, *HEADINGS) if text_of(h) in self.false]:
                if heading is next(iter(elements(page.content)), None):
                    opened.add(page.path)
                after = heading.nextSibling
                while after is not None and after.nodeType != Node.ELEMENT_NODE:
                    after = after.nextSibling
                for node in [heading, *every(heading)]:
                    self.move_places(node, after or page.content)
                heading.parentNode.removeChild(heading)
                page.changed = True
        return opened

    def merge_pages(self, opened):
        """Makes one file of those that were cut where the text goes on."""
        kept = []
        for page in self.pages:
            first = next(iter(elements(page.content)), None)
            self.put(page.path, '', first or page.content)
            before = kept[-1] if kept else None
            last = elements(before.content)[-1:] if before else []
            cut = (first is not None and last and is_text(first) and is_text(last[0])
                   and goes_on(text_of(last[0]), text_of(first)))
            if (before and first is not None and last and (cut or page.path in opened and is_text(last[0]))
                    and page.path not in self.book.navigation and before.path not in self.book.navigation
                    and before.look() == page.look() and self.share_namespaces(before, page)):
                self.keep_ids_apart(before, page)
                target = before.content
                for node in list(page.content.childNodes):
                    target.appendChild(node)
                before.changed = True
                self.gone.add(page.path)
            else:
                kept.append(page)
        self.pages = kept

    @staticmethod
    def share_namespaces(target, source):
        """Gives the target the source's prefixes; False when one means something else there."""
        missing = {}
        for key, value in source.root.attributes.items():
            if key.startswith('xmlns'):
                if target.root.hasAttribute(key) and target.root.getAttribute(key) != value:
                    return False
                missing[key] = value
        for key, value in missing.items():
            target.root.setAttribute(key, value)
        return True

    @staticmethod
    def keep_ids_apart(target, source):
        """Renames the ids of the source that the target has too."""
        taken = {e.getAttribute('id') for e in every(target.body)}
        for node in every(source.body):
            name = node.getAttribute('id')
            if name and name in taken:
                n = 2
                while f'{name}-{n}' in taken:
                    n += 1
                node.setAttribute('id', f'{name}-{n}')
            taken.add(node.getAttribute('id'))

    def find_chapters(self):
        """Makes headings of the lines that name a chapter, in a book with no headings of its own."""
        found = []
        for page in self.pages:
            for run in list(runs(page.body)):
                for node in run:
                    if not elements(node) and not CHAPTER.match(text_of(node)):
                        found += [(page, n) for n in self.free_headings(page, node)]
                    elif CHAPTER.match(text_of(node)):
                        found.append((page, node))
        # The list of contents names the chapters too: the book starts at the last "Chapter one".
        first = max((i for i, (_, n) in enumerate(found) if FIRST.match(text_of(n))), default=0)
        while first and self.follows(found[first - 1][1], found[first][1]):
            first -= 1
        if len(found) - first < 3:
            return
        for page, node in found[first:]:
            title = text_of(node)
            heading = self.renamed(page, node, 'h2', 'repaired')
            if self.chapters and self.follows(self.chapters[-1][0][-1], heading):
                self.chapters[-1][0].append(heading)
                self.chapters[-1][1] += '. ' + title.rstrip('.')
            else:
                self.chapters.append([[heading], title.rstrip('.')])
            page.changed = True

    @staticmethod
    def follows(before, after):
        """Whether one element comes right after the other."""
        node = before.nextSibling
        while node is not None and node.nodeType != Node.ELEMENT_NODE:
            node = node.nextSibling
        return node is after

    def free_headings(self, page, node):
        """Takes the chapter headings caught inside a line out of it; returns them."""
        parts = CAUGHT.split(text_of(node))
        if len(parts) < 3:
            return []
        node.firstChild.data = parts[0]
        for extra in node.childNodes[1:]:
            node.removeChild(extra)
        found, after = [], node
        for n, part in enumerate(parts[1:]):
            is_heading = n % 2 == 0
            for piece in re.split(r'\s+(?=Розділ |Глава )', part) if is_heading else [part]:
                made = make(page.document, node, node.localName, piece)
                if node.getAttribute('class'):
                    made.setAttribute('class', node.getAttribute('class'))
                node.parentNode.insertBefore(made, after.nextSibling)
                after = made
                if is_heading:
                    found.append(made)
        page.changed = True
        return found

    def renamed(self, page, node, name, cls):
        """Renames an element and keeps the addresses that lead to it."""
        made = rename(page.document, node, name, cls)
        self.move_places(node, made)
        return made

    def join_run(self, page, run):
        """Joins the broken paragraphs of a run; returns how many were joined to the one before."""
        lines = [text_of(e) for e in run]
        verse = verse_lines(lines)
        joined, target = 0, run[0]
        for i in range(1, len(run)):
            if goes_on(lines[i - 1], lines[i], i - 1 in verse):
                self.join(page, target, run[i], lines[i])
                joined += 1
            else:
                target = run[i]
        if joined:
            page.changed = True
        return joined

    def join(self, page, target, node, text):
        """Moves the content of a paragraph to the end of the one it goes on from."""
        for child in reversed(list(target.childNodes)):
            if child.nodeType == Node.TEXT_NODE and not child.data.strip() or child.localName == 'br':
                target.removeChild(child)
            else:
                break
        space, end, start = ' ', last_text(target), first_text(node)
        if text[0] in GLUED:
            space = ''
        elif end is not None and start is not None:
            left = re.search(r'([^\W\d_]+)([-\xad])$', end.data.rstrip())
            right = re.match(r'[^\W\d_]+', start.data.lstrip())
            if left and right:
                space = ''
                if left[2] == '\xad' or (left[1] + right[0]).lower() in self.words:
                    end.data = end.data.rstrip()[:-1]
                    self.hyphens += 1
        if not space:
            if end is not None:
                end.data = end.data.rstrip()
            if start is not None:
                start.data = start.data.lstrip()
        else:
            target.appendChild(page.document.createTextNode(space))
        if node in self.addresses:
            mark = make(page.document, node, 'span')
            if node.getAttribute('id'):
                mark.setAttribute('id', node.getAttribute('id'))
            target.appendChild(mark)
            self.move_places(node, mark)
        while node.firstChild:
            target.appendChild(node.firstChild)
        node.parentNode.removeChild(node)

    def split_pages(self):
        """Starts a file at every chapter, and cuts those that are too long between two paragraphs."""
        starts = {headings[0] for headings, _ in self.chapters}
        taken = set(self.book.zip.namelist())
        pages = []
        for page in self.pages:
            pages.append(page)
            if not page.changed:
                continue
            groups, size = [[]], 0
            for node in list(page.content.childNodes):
                element = node.nodeType == Node.ELEMENT_NODE
                started = any(n.nodeType == Node.ELEMENT_NODE for n in groups[-1])
                if element and started and (node in starts or size > FILE_CHARS and is_text(node)):
                    groups.append([])
                    size = 0
                groups[-1].append(node)
                size += len(raw_text(node)) if element else 0
            stem, ext = posixpath.splitext(page.path)
            shell = page.shell() if groups[1:] else None
            n = 1
            for group in groups[1:]:
                n += 1
                while f'{stem}_{n}{ext}' in taken:
                    n += 1
                made = Page(f'{stem}_{n}{ext}', shell)
                target = next(e for e in every(made.root) if e.hasAttribute('data-repair'))
                target.removeAttribute('data-repair')
                for node in group:
                    target.appendChild(node)
                made.changed = True
                pages.append(made)
        # Now that no paragraph moves any more: the broken ones become real paragraphs.
        for page in pages:
            if page.changed:
                for run in list(runs(page.body)):
                    for node in run:
                        if node.localName == 'div':
                            its = node.getAttribute('class')
                            self.renamed(page, node, 'p', f'{its} repaired'.strip())
        self.pages = pages
        self.update_manifest()

    def update_manifest(self):
        """Lists the files the book has now, in their order."""
        book = self.book
        by_path = {book.path_of(i): i for i in book.items.values()}
        refs = {r.getAttribute('idref'): r for r in every(book.spine, 'itemref')}
        for path in self.gone:
            name = by_path[path].getAttribute('id')
            book.manifest.removeChild(by_path[path])
            if name in refs:
                book.spine.removeChild(refs.pop(name))
        before = None
        for n, page in enumerate(self.pages):
            if page.path in by_path:
                before = refs.get(by_path[page.path].getAttribute('id'))
                continue
            name = f'repaired-{n}'
            href = quote(posixpath.relpath(page.path, posixpath.dirname(book.opf_path) or '.'))
            book.manifest.appendChild(make(book.opf, book.manifest, 'item', id=name, href=href,
                                           **{'media-type': 'application/xhtml+xml'}))
            ref = make(book.opf, book.spine, 'itemref', idref=name)
            book.spine.insertBefore(ref, before.nextSibling if before is not None else None)
            before = ref

    def fix_contents(self):
        """Takes the counted headings out of the lists of contents and puts the chapters in."""
        documents = [(p.path, p.document) for p in self.pages]
        known = {path for path, _ in documents}
        documents += [(path, d) for path, d in self.book.contents.items() if path not in known]
        for path, document in documents:
            entries = [e for e in every(document, 'navPoint', 'li') if self.label(e) in self.false]
            if entries:
                place, parent, like = entries[0], entries[0].parentNode, entries[0]
            elif path in self.book.navigation:
                parent = next(every(document, 'navMap'), None) or next(
                    (o for n in every(document, 'nav') if 'toc' in n.getAttribute('epub:type')
                     for o in every(n, 'ol')), None)
                place, like = None, next(iter(elements(parent)), parent) if parent else None
            else:
                continue
            if parent is None:
                continue
            for n, (headings, title) in enumerate(self.chapters):
                parent.insertBefore(self.entry(document, like, headings[0], title, n), place)
            for entry in entries:
                for child in [e for e in elements(entry) if e.localName in ('navPoint', 'ol', 'ul')]:
                    if child.localName == 'navPoint':
                        entry.parentNode.insertBefore(child, entry)
                    elif text_of(child):
                        entry.parentNode.insertBefore(self.wrapped(document, entry, child), entry)
                entry.parentNode.removeChild(entry)
            for n, point in enumerate(every(document, 'navPoint'), 1):
                point.setAttribute('playOrder', str(n))
            for page in self.pages:
                if page.path == path and (entries or self.chapters):
                    page.changed = True

    @staticmethod
    def wrapped(document, like, child):
        """A list entry around a list whose own entry goes away."""
        made = make(document, like, 'li')
        made.appendChild(child)
        return made

    @staticmethod
    def label(entry):
        """What an entry of a list of contents says, without the entries inside it."""
        inner = next((e for e in elements(entry) if e.localName in ('navLabel', 'a', 'span')), None)
        return text_of(inner) if inner is not None else ''

    def entry(self, document, like, heading, title, n):
        """An entry of a list of contents that leads to a chapter."""
        heading.setAttribute('id', heading.getAttribute('id') or f'repaired-chapter-{n + 1}')
        # The address is one of the old kind; fix_links turns it into the real one.
        self.put('', str(n), heading)
        if like.localName in ('navPoint', 'navMap'):
            made = make(document, like, 'navPoint', id=f'repaired-{n + 1}', playOrder='0')
            label = make(document, like, 'navLabel')
            label.appendChild(make(document, like, 'text', title))
            made.appendChild(label)
            made.appendChild(make(document, like, 'content', src=f'repaired:{n}'))
        else:
            made = make(document, like, 'li')
            if like.localName == 'li' and like.getAttribute('class'):
                made.setAttribute('class', like.getAttribute('class'))
            made.appendChild(make(document, like, 'a', title, href=f'repaired:{n}'))
        return made

    def fix_links(self):
        """Leads every link of the book to where its place is now."""
        home = {}
        for page in self.pages:
            home[page.content] = home[page.body] = page
            for node in every(page.body):
                home[node] = page
        starts = {next(iter(elements(p.content)), p.content) for p in self.pages}
        used = {e.getAttribute('id') for p in self.pages for e in every(p.body)}

        def address(here, base, link):
            """The address of a link that stands in the file `here` and stood in `base`; None: as it was."""
            if link.startswith('repaired:'):
                old, name, node = None, '', self.places['', link[9:]]
            else:
                path, _, name = link.partition('#')
                if re.match(r'[a-z][a-z0-9+.-]*:', link, re.I):
                    return None
                old = posixpath.normpath(posixpath.join(posixpath.dirname(base), unquote(path))) if path else base
                name = unquote(name)
                node = self.places.get((old, name))
                if node is None and old in self.gone:
                    node = self.places[old, '']
            page = home.get(node)
            if page is None:
                return None
            if here == base and page.path == old and (node.getAttribute('id') == name if name else node in starts):
                return None
            target = '' if page.path == here else quote(
                posixpath.relpath(page.path, posixpath.dirname(here) or '.'))
            if node in starts and target and not node.getAttribute('id'):
                return target
            if not node.getAttribute('id'):
                n = 1
                while f'repaired-place-{n}' in used:
                    n += 1
                used.add(f'repaired-place-{n}')
                node.setAttribute('id', f'repaired-place-{n}')
                page.changed = True
            return f"{target}#{quote(node.getAttribute('id'))}"

        documents = [(p.path, p.document, p) for p in self.pages]
        known = {p.path for p in self.pages}
        documents += [(path, d, None) for path, d in self.book.contents.items() if path not in known]
        documents.append((self.book.opf_path, self.book.opf, None))
        for path, document, page in documents:
            names = ('reference',) if document is self.book.opf else ('a', 'area', 'content')
            for node in every(document, *names):
                for key in ('href', 'src'):
                    link = node.getAttribute(key)
                    new = address(path, self.bases.get(node, path), link) if link else None
                    if new is not None:
                        node.setAttribute(key, new)
                        if page:
                            page.changed = True


def book_text(pages, headings, entries):
    """The book's text without white space, hyphens and the given headings and entries of lists; its hyphens."""
    parts = []

    def walk(node):
        for child in node.childNodes:
            if child.nodeType in (Node.TEXT_NODE, Node.CDATA_SECTION_NODE):
                parts.append(child.data)
            elif child.nodeType == Node.ELEMENT_NODE:
                skipped = headings if child.localName in HEADINGS else entries if child.localName == 'li' else ()
                if skipped and text_of(child) in skipped:
                    continue
                walk(child)
    for page in pages:
        walk(page.body)
    text = re.sub(r'\s+', '', ''.join(parts))
    return re.sub('[-\xad]', '', text), len(re.findall('[-\xad]', text))


def count_kept(pages):
    """How many pictures and pieces of markup the book has."""
    return collections.Counter(e.localName for p in pages for e in every(p.body)
                               if e.localName in ('img', 'image', 'i', 'em', 'b', 'strong', 'sup', 'sub', 'table'))


def repair(source, target=None):
    """Repairs a book into a new file; with no target only looks. Returns what was, or would be, done."""
    book = Book(source)
    marked = bool(book.mark)
    try:
        work = Repair(book)
        work.run()
        if target is None:
            return work.report
        if os.path.exists(target):
            raise CannotRepair(f'{target} exists already')
        part = f'{target}.part'
        try:
            write(book, work, part)
            check(source, part, work)
            # Unlike os.replace, on Windows this fails when the target has appeared meanwhile.
            os.rename(part, target)
        finally:
            if os.path.exists(part):
                os.remove(part)
        return work.report
    except NothingToRepair as reason:
        reason.args[1]['marked'] = marked
        raise
    finally:
        book.zip.close()


def write(book, work, path):
    """Writes the book; files the repair didn't touch are copied as they are."""
    changed = {p.path: serialize(p.document) for p in work.pages if p.changed}
    for name, document in book.contents.items():
        changed.setdefault(name, serialize(document))
    changed[book.opf_path] = serialize(book.opf)
    with zipfile.ZipFile(path, 'x', zipfile.ZIP_DEFLATED) as out:
        out.writestr('mimetype', 'application/epub+zip', zipfile.ZIP_STORED)
        for info in book.zip.infolist():
            if info.filename == 'mimetype' or info.is_dir() or info.filename in work.gone:
                continue
            data = changed.pop(info.filename, None)
            out.writestr(info.filename, book.zip.read(info) if data is None else data)
        for name, data in changed.items():
            out.writestr(name, data)


def check(source, path, work):
    """Reads the new file back and compares it with the book: no text, picture or markup may be lost."""
    old, new = Book(source), Book(path)
    try:
        entries = work.false | {title for _, title in work.chapters}
        before, after = (book_text(b.pages, work.false, entries) for b in (old, new))
        if before[0] != after[0] or before[1] - after[1] != work.hyphens:
            raise CannotRepair('the text came out different, nothing was written')
        if count_kept(old.pages) != count_kept(new.pages):
            raise CannotRepair('pictures or markup came out different, nothing was written')
    finally:
        old.zip.close()
        new.zip.close()


def main(arguments=None):
    options = argparse.ArgumentParser(description='Joins the paragraphs of an EPUB that were broken mid-sentence.')
    options.add_argument('book')
    options.add_argument('target', nargs='?', help='the new file; by default "<book> (repaired).epub" beside it')
    options.add_argument('--check', action='store_true', help='only say what would be done')
    options.add_argument('--json', action='store_true', help='print the result as JSON')
    given = options.parse_args(arguments)
    target = None if given.check else given.target or os.path.splitext(given.book)[0] + ' (repaired).epub'
    try:
        result, code = {'status': 'broken' if given.check else 'repaired', **repair(given.book, target)}, 0
    except NothingToRepair as reason:
        result, code = {'status': 'sound', 'reason': reason.args[0], **reason.args[1]}, 3
    except (CannotRepair, OSError) as reason:
        result, code = {'status': 'error', 'reason': str(reason)}, 1
    if target and not code:
        result['target'] = target
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8')
    print(json.dumps(result, ensure_ascii=False) if given.json
          else '\n'.join(f"{k.replace('_', ' ')}: {v}" for k, v in result.items()))
    return code


if __name__ == '__main__':
    sys.exit(main())
