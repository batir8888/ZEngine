"""Local multi-view contour editor. Python 3 + Tk, no third-party packages."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import tkinter as tk
from tkinter import filedialog, messagebox, ttk

ROOT = Path(__file__).resolve().parents[2]
BG = "#191d24"
FG = "#e3e7ed"
MUTED = "#a9b5c5"
ACCENT = "#72dfd1"


class Editor:
    def __init__(self, window, worker, directory, options, model):
        self.window, self.worker, self.directory = window, worker, directory
        self.model = model
        self.size = options["tile_size"]
        self.active = None
        self.landmarks = {}
        self.selected = None
        self.pending = None
        self.dirty = False
        self.canvases, self.photos = [], []
        self.opacity = tk.DoubleVar(value=(options.get("compare") or {}).get("overlay", 0.4))
        self.wire = tk.BooleanVar(value=options.get("wireframe", True))
        self.lock = tk.BooleanVar(value=bool(options.get("refs")))
        self.edges = tk.BooleanVar()
        parts = self.read()["parts"]
        self.part = tk.StringVar(value=parts[0])
        self.protect = tk.StringVar()
        self.radius = tk.IntVar(value=round(self.size / 8))
        self.info = tk.StringVar(value="Захватите край модели мышью. Esc отменяет движение.")
        window.title(f"ZEngine   /   Контур     •     {model.name}")
        window.configure(bg=BG, padx=14, pady=12)
        window.resizable(False, False)
        window.protocol("WM_DELETE_WINDOW", self.close)
        panel = tk.Frame(window, bg=BG, padx=12)
        panel.grid(row=0, column=1, sticky="new")

        def label(text, color=FG, top=8):
            tk.Label(panel, text=text, fg=color, bg=BG, font=("Segoe UI", 10)).pack(anchor="w", pady=(top, 4))

        def check(text, var, cmd=None):
            tk.Checkbutton(panel, text=text, bg=BG, fg=FG, selectcolor="#293241", activebackground=BG,
                           activeforeground=FG, font=("Segoe UI", 10), variable=var, command=cmd).pack(anchor="w")

        def button(text, cmd, bg="#323b49", fg=FG):
            tk.Button(panel, text=text, bg=bg, fg=fg, anchor="w", padx=12, pady=6,
                      cursor="hand2", relief="flat", font=("Segoe UI", 10), command=cmd).pack(fill="x", pady=3)

        def scale(var, a, b, step, cmd=None):
            tk.Scale(panel, from_=a, to=b, resolution=step, orient="horizontal", length=225, variable=var,
                     highlightthickness=0, bg=BG, fg=FG, activebackground=ACCENT, troughcolor="#303b4c",
                     command=cmd).pack(fill="x")

        label("КОНТУР     /     ZENGINE", ACCENT, 0)
        label("Деталь", MUTED)
        picker = ttk.Combobox(panel, values=parts, textvariable=self.part, state="readonly", width=28)
        picker.pack(fill="x")
        picker.bind("<<ComboboxSelected>>", lambda _: self.cancel())
        label("Радиус в пикселях", MUTED)
        scale(self.radius, 4, self.size // 2, 1)
        label("Наложение референса", MUTED)
        scale(self.opacity, 0, 1, 0.05, lambda _: self.send("draw"))
        check("Показать сетку", self.wire, lambda: self.send("draw"))
        check("Захватывать все рёбра", self.edges)
        check("Защитить совпадения", self.lock)
        label("Защита по тегам через запятую", MUTED)
        ttk.Entry(panel, textvariable=self.protect).pack(fill="x", pady=(0, 16))
        label("Shift + щелчок   ·   выбрать ориентир", MUTED, 0)
        button("Подогнать по видам     Enter", self.fit)
        button("Отменить      Ctrl + Z", lambda: self.history("undo"))
        button("Повторить     Ctrl + Y", lambda: self.history("redo"))
        button("Сохранить копию…", self.save, ACCENT, "#10262c")
        grid = tk.Frame(window, bg=BG)
        grid.grid(row=0, column=0, sticky="n")
        for i, view in enumerate(options["views"]):
            frame = tk.Frame(grid, bg=BG)
            frame.grid(row=i // 2, column=i % 2, padx=4, pady=3)
            title = view if isinstance(view, str) else view["label"]
            tk.Label(frame, text=f"0{i+1}     {title.upper()}", font=("Segoe UI", 9, "bold"), anchor="w",
                     bg=BG, fg=MUTED).pack(fill="x")
            c = tk.Canvas(frame, width=self.size, height=self.size, bg="#2a2e36",
                          highlightthickness=0, cursor="crosshair")
            c.pack()
            self.canvases.append(c)
            c.bind("<ButtonPress-1>", lambda e, index=i: self.press(index, e))
            c.bind("<Shift-ButtonPress-1>", lambda e, index=i: self.pick(index, e))
            c.bind("<ButtonPress-3>", lambda _: self.drop_landmark())
            c.bind("<B1-Motion>", self.drag)
            c.bind("<ButtonRelease-1>", self.release)
            c.bind("<Motion>", self.cursor)
            c.bind("<Leave>", lambda e: e.widget.delete("brush"))
        tk.Label(window, textvariable=self.info, anchor="w", bg=BG, fg=ACCENT, font=("Segoe UI", 10),
                 wraplength=2*self.size + 180).grid(row=1, column=0, columnspan=2, sticky="ew", pady=(6, 0))
        window.bind("<Escape>", lambda _: self.cancel())
        window.bind("<Return>", lambda _: self.fit())
        window.bind("<Control-z>", lambda _: self.history("undo"))
        window.bind("<Control-y>", lambda _: self.history("redo"))
        window.bind("<Control-s>", lambda _: self.save())
        self.send("draw")

    def read(self):
        line = self.worker.stdout.readline()
        if not line:
            raise RuntimeError("Модуль моделирования завершился. Проверьте путь к модели и референсам.")
        return json.loads(line)

    def send(self, action, **data):
        msg = dict(action=action, opacity=self.opacity.get(), wire=self.wire.get(), **data)
        self.worker.stdin.write(json.dumps(msg, ensure_ascii=False) + "\n")
        self.worker.stdin.flush()
        result = self.read()
        if "error" in result:
            self.info.set(result["error"])
            return None
        if action == "pick":
            return result
        self.photos = [tk.PhotoImage(file=str(self.directory / f"tile{i}.ppm"))
                       for i in range(len(self.canvases))]
        for canvas, photo in zip(self.canvases, self.photos):
            canvas.delete("model")
            canvas.create_image(0, 0, anchor="nw", image=photo, tags="model")
            canvas.tag_lower("model")
        return result

    def cursor(self, event):
        c, x, y, r = event.widget, event.x, event.y, self.radius.get()
        c.delete("brush")
        c.create_oval(x-r, y-r, x+r, y+r, outline=ACCENT, tags="brush")

    def protections(self):
        return dict(protect=[s.strip() for s in self.protect.get().split(",") if s.strip()],
                    match_px=1.5 if self.lock.get() else None)

    def markers(self):
        for i, canvas in enumerate(self.canvases):
            canvas.delete("landmark")
            canvas.delete("brush")
            for number, (vertex, mark) in enumerate(self.landmarks.items(), 1):
                point = mark["projections"][i]
                if point is None:
                    continue
                x, y = point
                color = ACCENT if vertex == self.selected else "#d2dbe5"
                canvas.create_oval(x-5, y-5, x+5, y+5, outline=color, width=2, tags="landmark")
                canvas.create_text(x+10, y-9, text=str(number), anchor="w", fill=color,
                                   font=("Segoe UI", 10, "bold"), tags="landmark")
                if i in mark["targets"]:
                    u, v = mark["targets"][i]
                    canvas.create_line(x, y, u, v, fill="#ffb965", width=2, arrow=tk.LAST, tags="landmark")
                    canvas.create_oval(u-3, v-3, u+3, v+3, outline="#ffb965", width=2, tags="landmark")

    def pick(self, index, event):
        if self.active is not None:
            self.cancel()
        picked = self.send("pick", view=index, part=self.part.get(), at=[event.x, event.y])
        if picked is not None:
            self.selected = picked["vertex"]
            self.landmarks.setdefault(self.selected, dict(picked, targets={}))
            self.markers()
            self.info.set(f"Вершина {self.selected}   ·   Щелчком задайте цель на одном или нескольких видах. "
                          "Shift добавляет точку, ПКМ удаляет, Enter применяет, Esc отменяет.")

    def drop_landmark(self):
        if self.selected is not None:
            del self.landmarks[self.selected]
            self.selected = next(reversed(self.landmarks), None)
            self.markers()
            self.info.set(f"Осталось ориентиров    {len(self.landmarks)}")

    def fit(self):
        if not self.landmarks:
            self.info.set("Выберите вершину с помощью Shift и левой кнопки мыши.")
            return
        views = [[] for _ in self.canvases]
        for vertex, mark in self.landmarks.items():
            if not mark["targets"]:
                self.info.set(f"Укажите целевое положение вершины {vertex} или удалите её правой кнопкой.")
                return
            for index, target in mark["targets"].items():
                views[index].append(dict(vertex=vertex, target=target))
        scale = next(iter(self.landmarks.values()))["metres_per_pixel"]
        targets = dict(part=self.part.get(), views=views, radius=self.radius.get()*scale, **self.protections())
        result = self.send("fit", targets=targets)
        if result is not None:
            self.dirty |= result["changed"] > 0
            self.cancel()
            self.info.set(f"Изменено вершин    {result['changed']}    ·    Ракурсов    {sum(map(bool, views))}")

    def press(self, index, event):
        if self.selected is not None:
            self.landmarks[self.selected]["targets"][index] = [event.x, event.y]
            self.markers()
            self.info.set("Цель установлена. Выберите ещё один вид или нажмите Enter для подгонки.")
            return
        self.cancel()
        pointer = dict(view=index, part=self.part.get(), at=[event.x, event.y],
                       radius=self.radius.get(), all_edges=self.edges.get(), **self.protections())
        result = self.send("begin", pointer=pointer)
        if result is not None:
            self.active = event.x, event.y
            x, y = result["anchor"]
            self.info.set(f"Привязка к ребру   {x:.1f} × {y:.1f} px     ·     Отпустите для применения")
            self.cursor(event)

    def drag(self, event):
        if self.active is None:
            return
        self.cursor(event)
        self.latest = [event.x, event.y]
        if self.pending is None:
            self.pending = self.window.after_idle(self.preview)

    def preview(self):
        self.pending = None
        if self.active is not None:
            self.send("drag", to=self.latest)

    def release(self, event):
        if self.active is not None:
            x, y = self.active
            self.active = None
            self.send("drag", to=[event.x, event.y])
            self.send("finish", commit=True)
            self.dirty |= (event.x, event.y) != (x, y)
            self.info.set(f"Смещение    {event.x - x:+d}, {event.y - y:+d} px")

    def cancel(self):
        if self.landmarks:
            self.landmarks.clear()
            self.selected = None
            self.markers()
            self.info.set("Выбор ориентиров отменён")
        if self.pending is not None:
            self.window.after_cancel(self.pending)
            self.pending = None
        if self.active is not None:
            self.active = None
            self.send("finish", commit=False)
            self.info.set("Движение отменено")

    def history(self, action):
        self.cancel()
        result = self.send(action)
        if result and result["changed"]:
            self.dirty = True
            self.info.set("Последняя правка отменена" if action == "undo" else "Правка восстановлена")
        else:
            self.info.set("История пуста")

    def save(self):
        self.cancel()
        path = filedialog.asksaveasfilename(defaultextension=".zmodel", initialdir=self.model.parent,
                                            initialfile=self.model.stem + "-edit.zmodel",
                                            title="Сохранить в новый файл", confirmoverwrite=False)
        if path and self.send("save", path=path) is not None:
            self.dirty = False
            self.info.set(f"Копия сохранена   {path}")

    def close(self):
        if not self.dirty or messagebox.askyesno("Контур", "Закрыть без сохранения изменений?"):
            self.window.destroy()


def open_worker(model, folder, options):
    settings = folder / "opts.json"
    settings.write_text(json.dumps(options), encoding="utf-8")
    cmd = ["cargo", "run", "--quiet", "-p", "zengine-model", "--example", "contours",
           "--", str(model.resolve()), str(folder.resolve()), str(settings.resolve())]
    return subprocess.Popen(cmd, cwd=ROOT / "rust", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("--ref", action="append", default=[], type=Path)
    parser.add_argument("--view", action="append")
    parser.add_argument("--tile", type=int)
    parser.add_argument("--options", type=Path, help="SheetOpts JSON with optional focus and compare.crops")
    args = parser.parse_args()
    window = tk.Tk()
    window.withdraw()
    opts = json.loads(args.options.read_text(encoding="utf-8-sig")) if args.options else {}
    if args.ref or opts.get("refs"):
        opts["refs"] = [str(Path(p).resolve()) for p in (args.ref or opts["refs"])]
    if args.view:
        opts["views"] = args.view
    opts.setdefault("views", ["front", "side", "back", "persp"])
    if not 1 <= len(opts["views"]) <= 8:
        parser.error("Choose between one and eight views")
    rows = (len(opts["views"]) + 1) // 2
    size = min(512, (window.winfo_screenheight() - 166) // rows, (window.winfo_screenwidth() - 360) // 2)
    opts["tile_size"] = args.tile or opts.get("tile_size", max(128, size))
    with tempfile.TemporaryDirectory(prefix="zengine-contour-") as tmp:
        with open_worker(args.model, Path(tmp), opts) as worker:
            try:
                Editor(window, worker, Path(tmp), opts, args.model.resolve())
                window.deiconify()
                window.mainloop()
            finally:
                worker.stdin.close()


if __name__ == "__main__":
    main()
