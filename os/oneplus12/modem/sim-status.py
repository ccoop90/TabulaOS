#!/usr/bin/env python3
"""Says whether the modem has taken the SIM into use: sim-status [SECONDS]

Now and then the modem comes up with the card read, but without a main session on it.
Then the phone has no network, and that does not change by itself: ModemManager reports
the SIM as missing and never asks again. Starting the modem anew has cured it, so
start-modem.sh does that once when this returns 2.

Returns 0 when a SIM is in use or none is there, 2 when one is there and was still left
out after SECONDS, and 1 when the modem did not say. It asks the modem's SIM service one
question, the card status, and prints states only. That answer holds no number of a card
or of a subscriber.

The message and its layout come from libqmi.
"""
import asyncio
import struct
import sys

from qmi import Client, Port, Refused

# The directory of services on the modem's message network (QRTR), as in ims-service.py.
CONTROL, NEW_SERVER, NEW_LOOKUP = 0xFFFFFFFE, 4, 10
SIM_SERVICE, CARD_STATUS = 11, 0x2F
NO_SESSION = 0xFFFF
PRESENT, FAULTY = 1, 2  # states of a card
STATES = {1: "detected", 2: "asks for its PIN", 3: "asks for its PUK", 4: "being checked",
          5: "PIN blocked", 6: "refused", 7: "ready"}  # of an application on a card
FINE, UNKNOWN, LEFT_OUT = 0, 1, 2
# Seconds: for the directory, for one answer, and for a card to show itself. The modem
# has run for some seconds when this is asked, and it sees a card within one.
LOOKUP, ANSWER, CARD = 5, 5, 3


async def find(open_port, service):
    """Where the modem offers a service."""
    found = asyncio.get_running_loop().create_future()

    def receive(data, sender):
        if sender[1] != CONTROL:
            return
        event, number, _, node, port = struct.unpack("<5I", data[:20].ljust(20, b"\0"))
        if event == NEW_SERVER and number == service and port and not found.done():
            found.set_result((node, port))

    directory = open_port(receive)
    try:
        directory.send(struct.pack("<5I", NEW_LOOKUP, service, 0, 0, 0),
                       (directory.address[0], CONTROL))
        async with asyncio.timeout(LOOKUP):
            return await found
    except TimeoutError:
        raise OSError("it offers no SIM service") from None
    finally:
        directory.close()


def read(status):
    """The main session, the state of each application, and the states of the cards."""
    if status is None:
        raise ValueError("its answer holds no card status")
    session, count = struct.unpack_from("<H6xB", status)
    at, applications, cards = 9, {}, []
    for card in range(count):
        cards.append(struct.unpack_from("<B4xB", status, at))  # its state, how many it holds
        at += 6
        for application in range(cards[-1][1]):
            # The state is the second of six bytes. A name follows, then seven bytes on PINs.
            state, name = struct.unpack_from("<xB4xB", status, at)
            at += 7 + name + 7
            applications[card << 8 | application] = state
    return session, applications, cards


async def sim_status(open_port, seconds, pause=0.5):
    """What start-modem.sh is told, and the words for its log."""
    loop = asyncio.get_running_loop()
    client = Client(open_port, await find(open_port, SIM_SERVICE))
    try:
        began = loop.time()
        while True:
            answer = await client.ask(CARD_STATUS, seconds=ANSWER)
            session, applications, cards = read(answer.get(0x10))
            if session != NO_SESSION:
                state = STATES.get(applications.get(session), "in a state not known here")
                return FINE, f"in use ({state})"
            waited = loop.time() - began
            usable = any(state == PRESENT and held for state, held in cards)
            if not usable and waited >= min(CARD, seconds):
                if any(state == FAULTY for state, _ in cards):
                    return FINE, "the modem cannot read the card"
                return FINE, "none in the phone"
            if waited >= seconds:
                return LEFT_OUT, "there, but the modem has not taken it into use"
            await asyncio.sleep(pause)
    finally:
        client.close()


def main(arguments):
    try:
        result, words = asyncio.run(sim_status(Port, float(arguments[0]) if arguments else 10))
    except (OSError, Refused, ValueError, struct.error) as error:
        result, words = UNKNOWN, f"the modem did not say ({error})"
    print(words)
    return result


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
