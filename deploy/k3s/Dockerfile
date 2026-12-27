FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
COPY ticket-server /usr/local/bin/ticket-server
RUN chmod 0555 /usr/local/bin/ticket-server
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/ticket-server"]
