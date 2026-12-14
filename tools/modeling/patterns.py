"""Visual editor for the pattern steps of a ZEngine recipe. Requires Python 3 and Tk."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
import json
import math
from pathlib import Path
import subprocess
import tempfile
import tkinter as tk
from tkinter import filedialog, messagebox, simpledialog, ttk

ROOT = Path(__file__).resolve().parents[2]
BG, SURFACE, INK, SOFT = "#161b24", "#202834", "#eef4fd", "#a4b4c9"
ACCENT, GOLD, EDGE = "#75e4c8", "#ffc27d", "#40526c"


def line_hit(p, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / max(dx*dx + dy*dy, 1e-14)
    t = min(1., max(0., t))
    q = a[0] + dx*t, a[1] + dy*t
    return math.dist(p, q), q


class Studio:
    def __init__(self, window, worker, folder, path, recipe, part=None):
        self.window, self.worker, self.folder, self.path = window, worker, folder, path
        self.recipe = recipe
        self.slot = next((i for i, s in enumerate(recipe.get("steps", []))
                          if s.get("op") == "pattern" and (not part or s["name"] == part)), None)
        if self.slot is None or not self.pattern.get("panels"):
            raise ValueError("В рецепте нет выкройки с указанным именем")
        self.pool = ThreadPoolExecutor(max_workers=1)
        self.job = self.pending = self.grab = self.point = None
        self.history, self.forward = [], []
        self.saved = deepcopy(recipe)
        self.index = self.edge = 0
        self.view = tk.StringVar(value="front")
        self.wire = tk.BooleanVar()
        self.status = tk.StringVar(value="Запускаю модуль моделирования…")
        self.info = tk.StringVar()
        self.values = {k: tk.StringVar() for k in ("panel", "hem", "allowance", "pitch", "amplitude",
                                                    "fold", "seam", "gather", "tension", "grain")}
        self.size = max(274, min(492, (window.winfo_screenwidth()-346)//2, window.winfo_screenheight()-242))
        window.title(f"ZEngine    /    Выкройки     •     {path.name}")
        window.configure(bg=BG, padx=16, pady=14)
        window.resizable(False, False)
        window.protocol("WM_DELETE_WINDOW", self.close)

        def label(parent, text, color=INK, bold=False):
            return tk.Label(parent, text=text, fg=color, bg=BG, anchor="w",
                            font=("Segoe UI", 10, "bold" if bold else "normal"))

        def button(parent, text, action, strong=False):
            return tk.Button(parent, text=text, bg=ACCENT if strong else "#314056", fg=BG if strong else INK,
                             padx=12, pady=5, relief="flat", font=("Segoe UI", 10), command=action, cursor="hand2")

        def choice(parent, key, values, callback):
            box = ttk.Combobox(parent, values=values, textvariable=self.values[key], state="readonly", width=16)
            box.bind("<<ComboboxSelected>>", lambda _: callback())
            return box

        title = tk.Frame(window, bg=BG)
        title.grid(row=0, column=0, columnspan=3, sticky="ew", pady=(0, 12))
        label(title, "ZENGINE   /   ВЫКРОЙКИ", ACCENT, True).pack(side="left")
        label(title, f"      {self.pattern['name']}    •    {path.name}", SOFT).pack(side="left")
        button(title, "Сохранить копию…", self.save, True).pack(side="right", padx=(14, 0))
        button(title, "Повторить", lambda: self.undo(True)).pack(side="right", padx=(6, 0))
        button(title, "Отменить", self.undo).pack(side="right")
        left = tk.Frame(window, bg=BG)
        left.grid(row=1, column=0, sticky="n")
        label(left, "01    Раскрой", bold=True).pack(anchor="w", pady=(0, 8))
        self.board = c = tk.Canvas(left, width=self.size, height=self.size, bg=SURFACE,
                                   highlightthickness=0, cursor="crosshair")
        c.pack()
        c.bind("<ButtonPress-1>", self.press)
        c.bind("<B1-Motion>", self.drag)
        c.bind("<ButtonRelease-1>", self.release)
        c.bind("<ButtonPress-3>", self.insert)
        c.bind("<Delete>", self.remove)
        metadata = label(left, "", GOLD)
        metadata.configure(textvariable=self.info)
        metadata.pack(anchor="w", pady=(8, 0))

        mid = tk.Frame(window, bg=BG)
        mid.grid(row=1, column=1, sticky="n", padx=12)
        top = tk.Frame(mid, bg=BG)
        top.pack(fill="x", pady=(0, 8))
        label(top, "02    Сборка", bold=True).pack(side="left")
        views = ttk.Combobox(top, values=["front", "side", "back", "persp", "persp_back"],
                             textvariable=self.view, width=12, state="readonly")
        views.pack(side="right")
        views.bind("<<ComboboxSelected>>", lambda _: self.refresh())
        self.preview = tk.Canvas(mid, width=self.size, height=self.size, bg="#292e36", highlightthickness=0)
        self.preview.pack()
        self.preview.create_text(self.size/2, self.size/2, text="Построение модели…", fill=SOFT)
        tk.Checkbutton(mid, text="Показать сетку", fg=INK, bg=BG, activebackground=BG,
                       activeforeground=INK, selectcolor=SURFACE, font=("Segoe UI", 10), variable=self.wire,
                       command=self.refresh).pack(anchor="w", pady=(6, 0))

        panel = tk.Frame(window, bg=BG, padx=5)
        panel.grid(row=1, column=2, sticky="new")
        panel.columnconfigure(1, weight=1)
        label(panel, "03    Полотнище", bold=True).grid(row=0, column=0, columnspan=2, sticky="w", pady=(0, 8))
        self.panels = choice(panel, "panel", [], self.switch)
        self.panels.grid(row=1, column=0, sticky="ew")
        button(panel, "Добавить", self.add).grid(row=1, column=1, sticky="ew", padx=(6, 0))

        def field(row, text, key):
            label(panel, text, SOFT).grid(row=row, column=0, sticky="w", pady=4)
            box = ttk.Entry(panel, textvariable=self.values[key], width=11, justify="right")
            box.grid(row=row, column=1, sticky="ew", padx=(6, 0))
            box.bind("<Return>", lambda _: self.apply())

        field(2, "Край, мм", "hem")
        field(3, "Припуск, мм", "allowance")
        field(4, "Волокна, °", "grain")
        label(panel, "Складки", ACCENT, True).grid(row=5, column=0, sticky="w", pady=(10, 4))
        choice(panel, "fold", ["wave", "knife", "box"], lambda: None).grid(row=5, column=1, sticky="ew", padx=(6, 0))
        field(6, "Шаг, мм", "pitch")
        field(7, "Высота, мм", "amplitude")
        label(panel, "Пришить к краю", ACCENT, True).grid(row=8, column=0, columnspan=2, sticky="w", pady=(12, 4))
        self.seams = choice(panel, "seam", [], lambda: None)
        self.seams.grid(row=9, columnspan=2, sticky="ew")
        field(10, "Сборка, ×", "gather")
        field(11, "Натяжение", "tension")
        button(panel, "Применить", self.apply).grid(row=12, columnspan=2, sticky="ew", pady=(12, 0))
        label(window, "Перетащите вершину • Shift для привязки к 5 мм • ПКМ на крае добавляет точку • Delete удаляет точку",
              SOFT).grid(row=2, column=0, columnspan=3, sticky="w", pady=(10, 0))
        status = label(window, "", ACCENT)
        status.configure(textvariable=self.status, wraplength=self.size*2+244)
        status.grid(row=3, column=0, columnspan=3, sticky="w", pady=(4, 0))
        window.bind("<Control-z>", lambda _: self.undo())
        window.bind("<Control-y>", lambda _: self.undo(True))
        window.bind("<Control-s>", lambda _: self.save())
        window.bind("<Escape>", self.cancel)
        self.select()
        self.refresh()

    @property
    def pattern(self):
        return self.recipe["steps"][self.slot]

    @property
    def panel(self):
        return self.pattern["panels"][self.index]

    @property
    def outline(self):
        return self.panel["outline"]

    def address(self):
        return [self.panel["name"], self.edge]

    def select(self, fit=True):
        self.index = min(self.index, len(self.pattern["panels"])-1)
        self.edge %= len(self.outline)
        self.panels["values"] = [p["name"] for p in self.pattern["panels"]]
        self.panels.current(self.index)
        if fit:
            x, y = zip(*self.outline)
            self.center = (min(x)+max(x))/2, (min(y)+max(y))/2
            self.zoom = (self.size-104)/max(max(x)-min(x), max(y)-min(y), 1e-4)
        edges = [[p["name"], i] for p in self.pattern["panels"] for i in range(len(p["outline"]))
                 if [p["name"], i] != self.address()]
        self.links = {f"{p}   /   {i+1}": [p, i] for p, i in edges}
        self.seams["values"] = ["Свободный край", *self.links]
        seam = next((s for s in self.pattern.get("seams", []) if self.address() in (s["a"], s["b"])), {})
        target = seam.get("b") if self.address() == seam.get("a") else seam.get("a")
        self.seams.current(edges.index(target)+1 if target in edges else 0)
        folds = self.panel.get("pleats") or {}
        length = math.dist(self.outline[self.edge], self.outline[(self.edge+1) % len(self.outline)])
        for k, v in dict(hem=round(length*1000, 3), allowance=self.panel.get("allowance", 0)*1000,
                         grain=self.panel.get("fiber_deg", ""), fold=folds.get("profile", "wave"),
                         pitch=folds.get("pitch", 0.18)*1000, amplitude=folds.get("amplitude", 0)*1000,
                         gather=seam.get("gather", 1), tension=seam.get("tension", 1)).items():
            self.values[k].set(v)
        role = ("источник" if self.address() == seam.get("a") else "зависимый") if seam else "свободный"
        self.info.set(f"Край {self.edge+1}   ·   {length*1000:.1f} мм   ·   {role}")
        self.draw()

    def screen(self, p):
        return (self.size/2+(p[0]-self.center[0])*self.zoom, self.size/2-(p[1]-self.center[1])*self.zoom)

    def draw(self):
        c, n = self.board, self.size
        c.delete("all")
        pitch = 10 ** math.floor(math.log10(95/self.zoom))
        step = pitch*self.zoom
        if step < 24:
            step *= 2
        for offset in range(1+math.ceil(n/step)):
            x = self.screen((0, 0))[0] % step + offset*step
            y = self.screen((0, 0))[1] % step + offset*step
            c.create_line(x, 0, x, n, fill="#293545")
            c.create_line(0, y, n, y, fill="#293545")
        pts = [self.screen(p) for p in self.outline]
        c.create_polygon(pts, fill="#243f50")
        for i, p in enumerate(pts):
            q = pts[(i+1) % len(pts)]
            attached = any([self.panel["name"], i] in (s["a"], s["b"]) for s in self.pattern.get("seams", []))
            color = GOLD if i == self.edge else ACCENT if attached else "#7894b4"
            c.create_line(*p, *q, fill=color, width=3 if i == self.edge else 2)
            x, y = (p[0]+q[0])/2, (p[1]+q[1])/2
            c.create_oval(x-10, y-10, x+10, y+10, outline=color, fill=SURFACE)
            c.create_text(x, y, text=str(i+1), fill=color, font=("Segoe UI", 9, "bold"))
        for i, (x, y) in enumerate(pts):
            c.create_oval(x-5, y-5, x+5, y+5, outline=ACCENT, fill=GOLD if i == self.point else BG, width=2)
        if "fiber_deg" in self.panel:
            a = math.radians(self.panel["fiber_deg"])
            x, y = math.cos(a)*32, -math.sin(a)*32
            c.create_line(n/2-x, n/2-y, n/2+x, n/2+y, arrow="both", fill=ACCENT, width=2)
        c.create_text(14, 14, anchor="nw", text=self.panel["name"], fill=INK, font=("Segoe UI", 10, "bold"))
        c.create_line(16, n-17, 16+step, n-17, fill=SOFT, width=2)
        c.create_text(23+step, n-17, anchor="w", text=f"{step*1000/self.zoom:g} мм", fill=SOFT)

    def switch(self):
        self.index = self.panels.current()
        self.edge, self.point = 0, None
        self.select()

    def add(self):
        name = simpledialog.askstring("Полотнище", "Имя нового полотнища", parent=self.window)
        if not name or not name.strip() or any(name == p["name"] for p in self.pattern["panels"]):
            return
        before = deepcopy(self.recipe)
        self.index = len(self.pattern["panels"])
        self.edge, self.point = 0, None
        self.pattern["panels"].append({"name": name, "outline": [[-0.15,-0.15],[0.15,-0.15],[0.15,0.15],[-0.15,0.15]],
                                        "position": [0.35*self.index, 0, 0]})
        self.commit(before)

    def commit(self, before):
        if self.recipe != before:
            self.history = (self.history+[before])[-100:]
            self.forward.clear()
            self.refresh()
        self.select()

    def undo(self, redo=False):
        self.cancel()
        source, target = (self.forward, self.history) if redo else (self.history, self.forward)
        if source:
            target.append(self.recipe)
            self.recipe = source.pop()
            self.point = None
            self.select()
            self.refresh()

    def apply(self):
        before = deepcopy(self.recipe)
        try:
            def number(k):
                value = float(self.values[k].get().strip().replace(",", "."))
                if not math.isfinite(value):
                    raise ValueError(k)
                return value
            i, j = self.edge, (self.edge+1) % len(self.outline)
            a, b = self.outline[i], self.outline[j]
            length = number("hem")/1000
            if length <= 0 or math.dist(a, b) == 0:
                raise ValueError("Край имеет нулевую длину")
            if abs(length-math.dist(a, b)) > 1e-6:
                ratio = length/math.dist(a, b)
                self.outline[j] = [a[k]+(b[k]-a[k])*ratio for k in range(2)]
            self.panel["allowance"] = number("allowance")/1000
            if self.values["grain"].get().strip():
                self.panel["fiber_deg"] = number("grain")
            else:
                self.panel.pop("fiber_deg", None)
            height = number("amplitude")/1000
            if height:
                self.panel["pleats"] = {**(self.panel.get("pleats") or {}), "profile": self.values["fold"].get(),
                                        "pitch": number("pitch")/1000, "amplitude": height}
            else:
                self.panel.pop("pleats", None)
            seams = self.pattern.setdefault("seams", [])
            existing = next((s for s in seams if self.address() in (s["a"], s["b"])), None)
            link = self.links.get(self.values["seam"].get())
            if existing and link not in (existing["a"], existing["b"]):
                seams.remove(existing)
                existing = None
            if link:
                if existing is None:
                    existing = {"a": self.address(), "b": link}
                    seams.append(existing)
                existing.update(gather=number("gather"), tension=number("tension"))
        except (ValueError, ZeroDivisionError) as e:
            self.recipe = before
            self.status.set(f"Проверьте размеры и коэффициенты   ·   {e}")
            return
        self.commit(before)

    def nearest(self, event):
        p = (event.x, event.y)
        pts = [self.screen(q) for q in self.outline]
        return min((*line_hit(p, a, pts[(i+1) % len(pts)]), i) for i, a in enumerate(pts))

    def press(self, event):
        self.board.focus_set()
        distance, i = min((math.dist((event.x, event.y), self.screen(q)), i) for i, q in enumerate(self.outline))
        if distance < 12:
            self.point = self.edge = i
            self.grab = deepcopy(self.recipe)
        else:
            self.point = None
            self.edge = self.nearest(event)[2]
        self.select(False)

    def local(self, x, y, snap=False):
        p = self.center[0] + (x-self.size/2)/self.zoom, self.center[1] - (y-self.size/2)/self.zoom
        return [round(round(q/0.005)*0.005, 6) if snap else round(q, 6) for q in p]

    def drag(self, event):
        if self.grab is not None:
            self.outline[self.point] = self.local(event.x, event.y, event.state & 1)
            self.select(False)

    def release(self, event=None):
        if self.grab is not None:
            before, self.grab = self.grab, None
            self.commit(before)

    def cancel(self, event=None):
        if self.grab is not None:
            self.recipe, self.grab = self.grab, None
            self.select()

    def renumber(self, start, delta):
        name = self.panel["name"]
        def adjust(i):
            return (i+delta if i >= start else i) % (len(self.outline)+delta)
        for seam in self.pattern.get("seams", []):
            for key in ("a", "b"):
                if seam[key][0] == name:
                    seam[key][1] = adjust(seam[key][1])
        for step in self.recipe["steps"]:
            edge = step.get("edge")
            if (step.get("op") == "trim" and edge and edge[0] == self.pattern["name"]
                    and edge[1].rpartition(".")[0] == name and edge[1].rpartition(".")[2].isdigit()):
                edge[1] = f"{name}.{adjust(int(edge[1].rpartition('.')[2]))}"

    def insert(self, event):
        d, q, i = self.nearest(event)
        if d > 16 or min(math.dist(q, self.screen(p)) for p in self.outline) < 9:
            return
        before = deepcopy(self.recipe)
        self.point = self.edge = i+1
        self.renumber(i+1, 1)
        self.outline.insert(i+1, self.local(event.x, event.y))
        self.commit(before)

    def remove(self, event=None):
        if self.point is None or len(self.outline) <= 3:
            return
        before = deepcopy(self.recipe)
        self.renumber(self.point, -1)
        self.outline.pop(self.point)
        self.point = None
        self.commit(before)

    def request(self, data):
        self.worker.stdin.write(data+"\n")
        self.worker.stdin.flush()
        result = self.worker.stdout.readline()
        if not result:
            raise RuntimeError("Модуль моделирования завершился")
        return json.loads(result)

    def refresh(self):
        self.status.set("Проверяю выкройку, пересчитываю швы и отделку…")
        self.pending = json.dumps(dict(recipe=self.recipe, size=self.size, wire=self.wire.get(),
                                       view=self.view.get()), ensure_ascii=False)
        if self.job is None:
            self.start()

    def start(self):
        self.job = self.pool.submit(self.request, self.pending)
        self.pending = None
        self.window.after(32, self.poll)

    def poll(self):
        if not self.job.done():
            self.window.after(32, self.poll)
            return
        task, self.job = self.job, None
        if self.pending is not None:
            self.start()
            return
        try:
            response = task.result()
            if "error" in response:
                self.status.set("Показана последняя удачная сборка   ·   " + response["error"])
                return
            self.photo = tk.PhotoImage(file=str(self.folder/"preview.png"))
            self.preview.delete("all")
            self.preview.create_image(0, 0, anchor="nw", image=self.photo)
            self.status.set(f"Деталей   {response['parts']}     •     Граней   {response['faces']:,}".replace(",", " "))
        except (OSError, RuntimeError, tk.TclError, ValueError) as exc:
            self.status.set(str(exc))

    def save(self):
        self.cancel()
        if self.job is not None:
            self.status.set("Идёт пересчёт. Сохранение доступно после проверки.")
            return
        path = filedialog.asksaveasfilename(initialdir=self.path.parent, initialfile=self.path.stem+"-edit.json",
                    title="Сохранить копию рецепта или модели", defaultextension=".json", confirmoverwrite=False,
                    filetypes=[("Рецепт", "*.json"), ("Модель", "*.zmodel")])
        if not path:
            return
        dest = Path(path)
        try:
            if dest.suffix.lower() not in (".json", ".zmodel"):
                raise ValueError("Выберите .json или .zmodel")
            model = dest.suffix.lower() == ".zmodel"
            result = self.request(json.dumps(dict(recipe=self.recipe, view=self.view.get(), size=self.size, save=model)))
            if "error" in result:
                self.status.set(result["error"])
                return
            raw = ((self.folder/"pattern.zmodel").read_bytes() if model else
                   (json.dumps(self.recipe, indent=2, ensure_ascii=False)+"\n").encode())
            with dest.open("xb") as file:
                file.write(raw)
            self.saved = deepcopy(self.recipe)
            self.status.set(f"Копия сохранена   {dest}")
        except FileExistsError:
            self.status.set("Файл уже существует. Выберите новое имя копии.")
        except (OSError, ValueError, RuntimeError) as exc:
            self.status.set(str(exc))

    def close(self):
        if self.saved != self.recipe and not messagebox.askyesno("Выкройки", "Закрыть без сохранения изменений?"):
            return
        self.window.destroy()


def open_worker(folder):
    cmd = ["cargo", "run", "--quiet", "-p", "zengine-model", "--example", "pattern", "--", str(folder.resolve())]
    return subprocess.Popen(cmd, cwd=ROOT / "rust", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recipe", nargs="?", type=Path, default=ROOT/"docs/modeling/atelier.json")
    parser.add_argument("--part", help="Name of the pattern step to edit")
    args = parser.parse_args()
    recipe = json.loads(args.recipe.read_text(encoding="utf-8-sig"))
    with tempfile.TemporaryDirectory(prefix="zengine-pattern-") as tmp:
        with open_worker(Path(tmp)) as worker:
            window = tk.Tk()
            app = None
            try:
                app = Studio(window, worker, Path(tmp), args.recipe.resolve(), recipe, args.part)
                window.mainloop()
            finally:
                if app:
                    app.pool.shutdown()
                worker.stdin.close()


if __name__ == "__main__":
    main()
