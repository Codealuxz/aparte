FROM node:24.21.0-alpine
WORKDIR /relais
ENV NODE_ENV=production DERRIERE_PROXY=1 PORT=8787
RUN corepack enable
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile --prod
COPY serveur.js ./
USER node
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=3s CMD wget -qO- http://127.0.0.1:8787/sante || exit 1
CMD ["node", "serveur.js"]
