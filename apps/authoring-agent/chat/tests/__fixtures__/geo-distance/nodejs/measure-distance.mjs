const EARTH_RADIUS = { kilometres: 6371, miles: 3958.8 };
const radians = (degrees) => (degrees * Math.PI) / 180;

function distance(from, to, radius) {
  const north = radians(to.latitude - from.latitude) / 2;
  const east = radians(to.longitude - from.longitude) / 2;
  const h =
    Math.sin(north) ** 2 +
    Math.cos(radians(from.latitude)) * Math.cos(radians(to.latitude)) * Math.sin(east) ** 2;
  return Math.round(2 * radius * Math.asin(Math.min(1, Math.sqrt(h))));
}

export const MeasureDistance = {
  create: ({ unit = "kilometres" }) => ({
    invoke: async ({ from, to }) => ({ distance: distance(from, to, EARTH_RADIUS[unit]) }),
  }),
};
