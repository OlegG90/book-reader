"""Tests of epub_repair.py: python -m unittest discover tools"""
import contextlib
import io
import json
import os
import re
import tempfile
import unittest
import zipfile

import epub_repair as er

OPF = '''<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata>
<manifest><item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>{items}</manifest>
<spine toc="ncx">{refs}</spine></package>'''
NCX = ('<?xml version="1.0"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>{}</navMap></ncx>')
POINT = '<navPoint id="n{0}" playOrder="{0}"><navLabel><text>{1}</text></navLabel><content src="{2}"/></navPoint>'
PAGE = ('<?xml version="1.0"?><!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml">'
        '<head><title>T</title></head><body>{}</body></html>')
CONTAINER = ('<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
             '<rootfile full-path="OPS/content.opf"/></rootfiles></container>')
# Two lines of one sentence; forty of them make a broken book.
BROKEN = ''.join(f'<div class="t">Рядок номер {n} має достатню довжину і тягнеться</div>'
                 f'<div class="t">далі до кінця речення {n}.</div>' for n in range(40))


class Case(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        self.source = os.path.join(self.folder, 'book.epub')
        self.target = os.path.join(self.folder, 'new.epub')

    def book(self, *bodies, points='', extra=None):
        """Writes a book with these bodies as its files p1.xhtml, p2.xhtml and so on."""
        names = [f'p{n}' for n in range(1, len(bodies) + 1)]
        with zipfile.ZipFile(self.source, 'w') as z:
            z.writestr('mimetype', 'application/epub+zip')
            z.writestr('META-INF/container.xml', CONTAINER)
            z.writestr('OPS/content.opf', OPF.format(
                items=''.join(f'<item id="{n}" href="{n}.xhtml" media-type="application/xhtml+xml"/>' for n in names),
                refs=''.join(f'<itemref idref="{n}"/>' for n in names)))
            z.writestr('OPS/toc.ncx', NCX.format(points))
            for name, body in zip(names, bodies):
                z.writestr(f'OPS/{name}.xhtml', PAGE.format(body))
            for name, data in (extra or {}).items():
                z.writestr(name, data)

    def repaired(self, *bodies, **more):
        """The report of the repair and the text of the new book's files by name."""
        self.book(*bodies, **more)
        report = er.repair(self.source, self.target)
        with zipfile.ZipFile(self.target) as z:
            self.assertEqual(z.infolist()[0].filename, 'mimetype')
            self.assertEqual(z.infolist()[0].compress_type, zipfile.ZIP_STORED)
            return report, {n.removeprefix('OPS/'): z.read(n).decode('utf-8', 'replace') for n in z.namelist()}

    def paragraphs(self, page):
        return [re.sub('<[^>]+>', '', p) for p in re.findall(r'<p\b[^>]*>.*?</p>', page, re.S)]


class Rules(unittest.TestCase):
    def test_goes_on(self):
        for before, after in (('він пішов до', 'міста.'), ('Ловелл повідомив їм', ', що завтра.'),
                              ('у 1838 році', '— сказав він.'), ('Король Георг', 'Четвертий помер.'),
                              ('«Так», — сказав Рамі.', 'і пішов.')):
            self.assertTrue(er.goes_on(before, after), (before, after))

    def test_does_not_go_on(self):
        for before, after in (('Він пішов.', 'Вона лишилась.'), ('Він сказав:', '«Ні».'), ('she replied,—', '“No.”'),
                              ('«Так»', '— Ні, — сказав він.'), ('Розділ сьомий', 'Quot linguas'),
                              ('і пішов', 'Розділ восьмий'), ('кінець вірша', 'КАРЛ V'), ('ВІЛЬЯМ ВОРДСВОРТ', 'Лондон')):
            self.assertFalse(er.goes_on(before, after), (before, after))

    def test_verse(self):
        self.assertEqual(er.verse_lines(['Текст.', 'Усі ми мріємо', 'Посміхатися', 'Любити', 'Кінець.']), {1, 2, 3})

    def test_false_headings(self):
        self.assertEqual(len(er.false_headings([f'Книга - {n}' for n in range(0, 3000, 500)])), 6)
        self.assertEqual(er.false_headings([f'Розділ {n}' for n in range(1, 30)]), set())


class Whole(Case):
    def refused(self, *bodies):
        self.book(*bodies)
        with self.assertRaises(er.NothingToRepair):
            er.repair(self.source, self.target)
        self.assertEqual(os.listdir(self.folder), ['book.epub'])

    def test_a_sound_book_is_refused(self):
        self.refused('<p>Ціле речення, яке ніхто не розривав.</p>' * 200 + BROKEN[:300].rsplit('<div', 1)[0])

    def test_verse_is_refused(self):
        self.refused('<p>короткий рядок</p>' * 100)


class Repaired(Case):
    def test_joins_and_marks(self):
        report, files = self.repaired(BROKEN)
        self.assertEqual((report['broken'], report['joined']), (40, 40))
        self.assertEqual(self.paragraphs(files['p1.xhtml'])[0],
                         'Рядок номер 0 має достатню довжину і тягнеться далі до кінця речення 0.')
        self.assertIn('<meta name="book-reader:repair" content="Fixed"/>', files['content.opf'])
        with self.assertRaises(er.NothingToRepair) as again:
            er.repair(self.target)
        self.assertTrue(again.exception.args[1]['marked'])

    def test_keeps_markup_pictures_and_entities(self):
        _, files = self.repaired(BROKEN + '<div class="t">Слово <i>кур</i>&nbsp;<img src="a.png" alt=""/></div>'
                                 '<div class="t">Він <i>читав</i></div><div class="t"><b>далі</b> &amp; далі.</div>',
                                 extra={'OPS/a.png': b'\x89PNG'})
        self.assertIn('Він <i>читав</i> <b>далі</b> &amp; далі.', files['p1.xhtml'])
        self.assertIn('<i>кур</i>\xa0<img', files['p1.xhtml'])

    def test_nothing_is_joined_across_a_picture(self):
        _, files = self.repaired(BROKEN + '<div class="t">перед</div><img src="a.png"/><div class="t">після</div>',
                                 extra={'OPS/a.png': b'\x89PNG'})
        self.assertNotIn('перед після', files['p1.xhtml'])

    def test_hyphens(self):
        report, files = self.repaired(BROKEN + '<div class="t">Ця довжи-</div><div class="t">на і західно-</div>'
                                      '<div class="t">східний край. Довжина.</div>')
        self.assertIn('Ця довжина і західно-східний край', files['p1.xhtml'])
        self.assertEqual(report['hyphens'], 1)

    def test_counted_headings_go_and_their_files_become_one(self):
        report, files = self.repaired(
            *[f'<h1 id="h{n}">Книга - {n * 500}</h1>{BROKEN}' + ('<div class="t">Речення без кінця</div>' if n == 1 else '')
              + ('<div class="t"><a href="#h1">назад</a></div>' if n == 2 else '') for n in range(6)],
            points=''.join(POINT.format(n + 1, f'Книга - {n * 500}', f'p{n + 1}.xhtml#h{n}') for n in range(6)))
        self.assertEqual(report['false_headings'], 6)
        self.assertNotIn('Книга - ', ''.join(files.values()))
        self.assertNotIn('p2.xhtml', files)
        self.assertNotIn('p2.xhtml', files['content.opf'])
        link = re.search(r'<a href="#([^"]+)">назад', files['p1.xhtml'])[1]
        self.assertIn(f'id="{link}"', files['p1.xhtml'])

    def test_links_follow_a_joined_paragraph(self):
        _, files = self.repaired(BROKEN + '<div class="t">Він ішов</div><div class="t" id="here">до міста.</div>',
                                 '<p><a href="p1.xhtml#here">Туди</a></p>')
        self.assertIn('Він ішов <span id="here"/>до міста.', files['p1.xhtml'])
        self.assertIn('href="p1.xhtml#here"', files['p2.xhtml'])

    def test_chapters(self):
        contents = '<div class="t">Розділ перший</div><div class="t">Розділ другий</div><div class="t">Розділ третій</div>'
        report, files = self.repaired(
            f'{contents}{BROKEN}<div class="t">Книга І</div><div class="t">Розділ перший</div>{BROKEN}'
            f'<div class="t">Так. Розділ другий Він пішов</div><div class="t">далі.</div>{BROKEN}'
            f'<div class="t">Розділ третій</div>{BROKEN}')
        self.assertEqual(report['chapters'], 3)
        self.assertEqual(re.findall(r'<text>([^<]*)', files['toc.ncx']),
                         ['Книга І. Розділ перший', 'Розділ другий', 'Розділ третій'])
        for name, place in re.findall(r'src="([^"#]*)#([^"]*)"', files['toc.ncx']):
            self.assertIn(f'<h2 class="repaired" id="{place}"', files[name])
            self.assertIn(f'href="{name}"', files['content.opf'])
        self.assertIn('Він пішов далі.', self.paragraphs(files['p1_3.xhtml']))

    def test_a_book_with_headings_keeps_them(self):
        body = ''.join(f'<h2>{n}</h2><div class="t">Розділ перший</div>{BROKEN}' for n in 'абв')
        report, files = self.repaired(body)
        self.assertEqual(report['chapters'], 0)
        self.assertEqual(files['p1.xhtml'].count('<h2'), 3)

    def test_long_files_are_split(self):
        _, files = self.repaired(BROKEN * 80)
        self.assertIn('p1_2.xhtml', files)
        self.assertEqual(files['content.opf'].count('<itemref'), sum(n.endswith('.xhtml') for n in files))

    def test_untouched_files_are_copied(self):
        whole = '<p>Ціле  речення.</p>'
        _, files = self.repaired(BROKEN, whole)
        self.assertEqual(files['p2.xhtml'], PAGE.format(whole))


class Refusals(Case):
    def test_never_overwrites(self):
        self.book(BROKEN)
        for target in (self.source, self.target):
            open(self.target, 'w').close()
            with self.assertRaises(er.CannotRepair):
                er.repair(self.source, target)
        self.assertEqual(os.path.getsize(self.target), 0)

    def test_protected_book(self):
        self.book(BROKEN, extra={'META-INF/encryption.xml': '<e><CipherReference URI="OPS/p1.xhtml"/></e>'})
        with self.assertRaises(er.CannotRepair):
            er.repair(self.source, self.target)

    def test_lost_text_writes_nothing(self):
        self.book(BROKEN)
        real = er.serialize
        er.serialize = lambda d: real(d).replace('номер 7 '.encode(), b'')
        self.addCleanup(setattr, er, 'serialize', real)
        with self.assertRaises(er.CannotRepair):
            er.repair(self.source, self.target)
        self.assertEqual(os.listdir(self.folder), ['book.epub'])

    def test_command_line(self):
        def run(*arguments):
            with contextlib.redirect_stdout(io.StringIO()) as out:
                code = er.main([*arguments, '--json'])
            return code, json.loads(out.getvalue())
        self.book(BROKEN)
        code, result = run('--check', self.source)
        self.assertEqual((code, result['status'], result['joined']), (0, 'broken', 40))
        self.assertEqual(os.listdir(self.folder), ['book.epub'])
        code, result = run(self.source)
        self.assertEqual((code, os.path.basename(result['target'])), (0, 'book (repaired).epub'))
        self.assertEqual(run(result['target'])[0], 3)
        with open(self.target, 'w') as bad:
            bad.write('not a book')
        self.assertEqual(run('--check', self.target)[0], 1)


if __name__ == '__main__':
    unittest.main()
