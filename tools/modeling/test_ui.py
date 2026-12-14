"""Exercise the actual Tk widgets and Cargo workers with hidden windows and disposable models."""

import json
from pathlib import Path
import tempfile
import time
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contours
import patterns


class StudioTest(unittest.TestCase):
    def setUp(self):
        self.window = tk.Tk()
        self.window.withdraw()
        self.addCleanup(self.window.destroy)
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def test_patterns_reindex_seams_rebuild_and_save_a_copy(self):
        path = patterns.ROOT / "docs/modeling/atelier.json"
        recipe = json.loads(path.read_text(encoding="utf-8"))
        worker = self.enterContext(patterns.open_worker(self.folder))
        app = patterns.Studio(self.window, worker, self.folder, path, recipe)
        self.addCleanup(app.pool.shutdown)

        # The first response may include a cold Cargo build. A single worker
        # processes the most recent recipe even if the user edits again.
        def ready():
            until = time.monotonic() + 1200
            while app.job is not None and time.monotonic() < until:
                self.window.update()
                time.sleep(0.01)
            self.assertIsNone(app.job)
            self.assertIn("Граней", app.status.get())

        ready()
        a, b = map(app.screen, app.outline[:2])
        app.insert(SimpleNamespace(x=(a[0]+b[0])/2, y=(a[1]+b[1])/2+10))
        self.assertEqual(len(app.outline), 5)
        self.assertEqual(app.pattern["seams"][0]["a"][1], 3)
        app.undo()
        self.assertEqual(len(app.outline), 4)
        app.undo(True)
        self.assertEqual(len(app.outline), 5)
        app.point = 1
        app.remove()
        self.assertEqual(app.pattern["seams"][0]["a"][1], 2)
        app.edge = 2
        app.select()
        app.values["tension"].set("0.78")
        app.apply()
        ready()
        self.assertEqual(app.pattern["seams"][0]["tension"], 0.78)
        dest = self.folder / "copy.json"
        with patch("patterns.filedialog.asksaveasfilename", return_value=str(dest)):
            app.save()
            self.assertEqual(json.loads(dest.read_text(encoding="utf-8")), app.recipe)
            app.save()
            self.assertIn("существует", app.status.get())

    def test_contour_and_landmark_history_through_worker(self):
        recipe = {"steps": [{"op": "patch", "name": "Panel", "resolution": [10, 10],
                            "controls": [[[-1, 1, 0], [1, 1, 0]], [[-1, -1, 0], [1, -1, 0]]]}]}
        with patterns.open_worker(self.folder) as builder:
            builder.stdin.write(json.dumps(dict(recipe=recipe, save=True))+"\n")
            builder.stdin.flush()
            self.assertEqual(json.loads(builder.stdout.readline())["parts"], 1)
        model = self.folder / "pattern.zmodel"
        original = model.read_bytes()
        opts = {"views": ["front", "side", "persp"], "tile_size": 256}
        worker = self.enterContext(contours.open_worker(model, self.folder, opts))
        app = contours.Editor(self.window, worker, self.folder, opts, model)

        def event(i, x, y):
            return SimpleNamespace(widget=app.canvases[i], x=x, y=y)

        def front():
            return self.window.tk.call(str(app.photos[0]), "data", "-format", "ppm")

        before = front()
        app.pick(0, event(0, 128, 128))
        self.assertEqual(app.selected, 60)
        app.press(0, event(0, 139, 135))
        app.press(1, event(1, 145, 135))
        app.fit()
        self.assertTrue(app.dirty, app.info.get())
        fitted = front()
        self.assertNotEqual(before, fitted)
        app.press(0, event(0, 232, 124))
        self.assertIsNotNone(app.active, app.info.get())
        app.drag(event(0, 225, 133))
        self.window.update_idletasks()
        app.release(event(0, 225, 133))
        app.history("undo")
        self.assertEqual(fitted, front())
        app.history("undo")
        self.assertEqual(before, front())
        app.history("redo")
        app.history("redo")
        dest = self.folder / "fitted.zmodel"
        with patch("contours.filedialog.asksaveasfilename", return_value=str(dest)):
            app.save()
        steps = json.loads(dest.read_text(encoding="utf-8"))["recipe"]["steps"]
        self.assertEqual([s["op"] for s in steps], ["patch", "fit_landmarks", "contour_drag"])
        self.assertEqual(model.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
