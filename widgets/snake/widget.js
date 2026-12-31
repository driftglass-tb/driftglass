import { button, canvas, clock, fill, number, row, storage, text, title, widget } from "driftglass";

const [WIDE, HIGH, SIDE] = [27, 18, 12];
const STEP = 110;

let snake, way, next, food, last, over;
const start = () => {
  snake = [[8, 9], [7, 9], [6, 9]];
  [way, next, last, over] = [[1, 0], [1, 0], 0, false];
  place();
};
const place = () => {
  do food = [Math.floor(Math.random() * WIDE), Math.floor(Math.random() * HIGH)];
  while (snake.some(([x, y]) => x === food[0] && y === food[1]));
};
start();

const ways = { up: [0, -1], w: [0, -1], down: [0, 1], s: [0, 1], left: [-1, 0], a: [-1, 0], right: [1, 0], d: [1, 0] };
const turn = (key) => {
  if (over && (key === "space" || key === "enter")) return start();
  const to = ways[key];
  // Not back into itself.
  if (to && to[0] !== -way[0] && to[1] !== -way[1]) next = to;
};

const move = (best) => {
  way = next;
  const head = [snake[0][0] + way[0], snake[0][1] + way[1]];
  const isOut = head[0] < 0 || head[1] < 0 || head[0] >= WIDE || head[1] >= HIGH;
  if (isOut || snake.some(([x, y]) => x === head[0] && y === head[1])) {
    over = true;
    if (snake.length - 3 > best.value) best.set(snake.length - 3);
    return;
  }
  snake.unshift(head);
  if (head[0] === food[0] && head[1] === food[1]) place();
  else snake.pop();
};

export default widget({
  title: "Snake",
  size: "wide",
  needs: { now: clock({ every: 1 / 60 }), best: storage(number, 0) },
  view: ({ now, best }) => {
    if (!over && now - last >= STEP) {
      if (last) move(best);
      last = now;
    }
    return [
      row(fill(title("Snake")), text(`${snake.length - 3}`), text(`Best ${best.value}`, { subtle: true })),
      canvas({ width: WIDE * SIDE, height: HIGH * SIDE, onKey: turn }, (g) => {
        g.rect(0, 0, g.width, g.height, { fill: "#0004", radius: 6 });
        g.circle((food[0] + 0.5) * SIDE, (food[1] + 0.5) * SIDE, 4.5, { fill: "attention" });
        snake.forEach(([x, y], index) => {
          g.rect(x * SIDE + 1, y * SIDE + 1, SIDE - 2, SIDE - 2, { fill: index ? "accent" : "text", radius: 3 });
        });
        if (over) g.text("Game over", g.width / 2, g.height / 2, { size: 22, bold: true, align: "center" });
      }),
      over && button("Play again", start, { primary: true }),
    ];
  },
});
